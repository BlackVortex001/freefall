//! Input. Background mode: window messages posted to the bound target only
//! (the window under the point, or the target's focused window), checked
//! against the target's pid and start time; the pointer never moves.
//! Drive mode: SendInput records tagged with EVENT_TAG in dwExtraInfo,
//! refused while the user holds a modifier (keys the agent holds aside), kept
//! on the target's window in Private mode; what the agent holds is tracked
//! and released (`keys::drive`, `Input::release_all`).

use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use freefall_client_core::backend::{Command, Field, FocusRead, Input, Secret, is_paste};
use freefall_client_core::plan::{Held, PlannedEvent};
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::{Mode, Point};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern, UIA_ButtonControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
    UIA_SplitButtonControlTypeId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GUI_INMENUMODE, GUI_POPUPMENUMODE, GUITHREADINFO, GetAncestor, GetCursorPos, GetForegroundWindow,
    GetGUIThreadInfo, GetSystemMetrics, GetWindowThreadProcessId, PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETTEXTLENGTH, WindowFromPoint,
};

use super::{monitor, probe};
use crate::background::{self, Msg};
use crate::keys::{self, EXTRA_INFO, Record};
use crate::uia::role;
use crate::winlist;

/// Holds what the agent holds down in drive mode, so the modifier guard
/// skips it and `release_all` lets go of it.
#[derive(Default)]
pub struct WinInput {
    held: Held,
    /// The layout the keys in `held` went down with (public #1561).
    held_layout: keys::HeldLayout<HKL>,
    /// Drive: the time the pointer takes to cross a screen; 0 jumps.
    glide_ms: u64,
    /// Background: the control `field` looked at last, until the next post.
    looked_at: Option<isize>,
    /// Names cells for this run only: a name tells nothing about the workbook.
    cells: RandomState,
}

/// Reads what an app says of its controls on a thread of its own: an app that
/// hangs must not delay a stop. None: no answer in time.
fn ask_app<T: Send + 'static>(read: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    if READS.load(Ordering::Relaxed) >= 4 {
        return None;
    }
    READS.fetch_add(1, Ordering::Relaxed);
    let (tx, answer) = channel();
    std::thread::spawn(move || {
        // SAFETY: this thread's own COM apartment, released below.
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() {
            let _ = tx.send(read());
            // SAFETY: pairs the CoInitializeEx above; no COM object is left.
            unsafe { CoUninitialize() };
        }
        READS.fetch_sub(1, Ordering::Relaxed);
    });
    answer.recv_timeout(FIELD_ANSWERS).ok()?
}

/// The window input goes to: the target's control, or the one in front.
fn input_window(mode: Mode, target: Option<TargetBinding>) -> Option<HWND> {
    match (mode, target) {
        (Mode::Background, Some(t)) => focus_window(t).ok(),
        // SAFETY: a plain read.
        _ => Some(unsafe { GetForegroundWindow() }).filter(|h| !h.is_invalid()),
    }
}

/// Field reads an app has not answered yet: past a few, no more are started.
static READS: AtomicUsize = AtomicUsize::new(0);

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("input: {what}: {e}")
}

/// The window is the bound instance's (same pid, same start time).
fn owned_by(h: HWND, target: TargetBinding) -> bool {
    !h.0.is_null() && probe::pid_of(h) == target.pid && probe::start_time(target.pid) == Some(target.start_time)
}

/// The target's control that takes keys: the thread's focus window; when
/// that is null (the app is in the background, so Windows reports no
/// focus), the caret's window, then the thread's active window, then the
/// topmost window. Each candidate must belong to the target.
fn focus_window(target: TargetBinding) -> Result<HWND, String> {
    let windows = probe::windows();
    let top = winlist::paint_order(&windows, target)
        .last()
        .map(|(h, _)| probe::hwnd(*h))
        .ok_or("off_target_window")?;
    // A Store app's input thread is its CoreWindow's, not the frame host's.
    let top = probe::hwnd(probe::owner_of(top).1);
    // SAFETY: plain queries on a window of the target.
    unsafe {
        let thread = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let candidates = if GetGUIThreadInfo(thread, &mut gui).is_ok() {
            [gui.hwndFocus, gui.hwndCaret, gui.hwndActive].map(|h| h.0 as isize)
        } else {
            [0; 3]
        };
        let h = probe::hwnd(winlist::first_window(&candidates, top.0 as isize));
        if !owned_by(h, target) {
            return Err("off_target_window".into());
        }
        Ok(h)
    }
}

fn post(h: HWND, msg: u32, wparam: usize, lparam: isize) -> Result<(), String> {
    // SAFETY: PostMessageW copies the values; the window was checked to be the target's.
    unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam)) }.map_err(err("post"))
}

fn text_length(h: HWND) -> Option<usize> {
    let mut length = 0usize;
    // SAFETY: WM_GETTEXTLENGTH takes no pointers; the out value outlives the call.
    let sent = unsafe {
        SendMessageTimeoutW(
            h,
            WM_GETTEXTLENGTH,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut length),
        )
    };
    (sent.0 != 0).then_some(length)
}

fn pause() {
    std::thread::sleep(Duration::from_millis(50));
}

fn background(
    events: &[PlannedEvent],
    target: TargetBinding,
    looked_at: Option<isize>,
) -> Result<&'static str, String> {
    let msgs = background::messages(events)?;
    let typing = events.iter().any(|e| matches!(e, PlannedEvent::Unicode { .. }));
    let mut focus: Option<HWND> = None;
    // The edit control typed into, and its text length before.
    let mut typed: Option<(HWND, usize)> = None;
    // The window keys go to, refused before the first post if it is deaf.
    let mut key_window = || -> Result<HWND, String> {
        if let Some(h) = focus {
            return Ok(h);
        }
        let h = focus_window(target)?;
        // Text goes only to the control that was looked at.
        if looked_at.is_some_and(|w| w != h.0 as isize) {
            return Err("off_target_window".into());
        }
        let class = probe::class_name(h);
        if typing {
            if !background::reads_text(&class) {
                return Err(background::TYPE_UNVERIFIABLE.into());
            }
            typed = Some((h, text_length(h).ok_or(background::TYPE_UNVERIFIABLE)?));
        } else if background::ignores_posted_input(&class) {
            return Err(background::INPUT_IGNORED.into());
        }
        Ok(*focus.insert(h))
    };
    for m in msgs {
        match m {
            Msg::Mouse { msg, x, y, wparam } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                // SAFETY: plain queries; the result is checked before use.
                let h = unsafe { WindowFromPoint(screen) };
                if !owned_by(h, target) {
                    return Err("off_target_window".into());
                }
                if background::ignores_posted_input(&probe::class_name(h)) {
                    return Err(background::INPUT_IGNORED.into());
                }
                let mut client = screen;
                // SAFETY: valid window and out pointer.
                unsafe {
                    let _ = ScreenToClient(h, &mut client);
                }
                post(h, msg, wparam, background::point_lparam(client.x, client.y))?;
            }
            Msg::Wheel { msg, x, y, delta } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                // SAFETY: as above.
                let h = unsafe { WindowFromPoint(screen) };
                if !owned_by(h, target) {
                    return Err("off_target_window".into());
                }
                if background::ignores_posted_input(&probe::class_name(h)) {
                    return Err(background::INPUT_IGNORED.into());
                }
                post(
                    h,
                    msg,
                    ((delta as u16) as usize) << 16,
                    background::point_lparam(screen.x, screen.y),
                )?;
            }
            Msg::Key { msg, vk } => {
                let h = key_window()?;
                // SAFETY: a pure mapping call.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                let extended = keys::EXTENDED_VKS.contains(&vk);
                post(h, msg, vk as usize, background::key_lparam(msg, scan, extended))?;
            }
            Msg::Char { unit } => {
                let h = key_window()?;
                post(h, background::WM_CHAR, unit as usize, 1)?;
            }
            Msg::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
        }
    }
    // shortcut: compares lengths, so text never leaves the field (password
    // boxes included); typing over an equally long selection reads as a
    // failure. Compare contents if that shows up.
    if let Some((h, before)) = typed
        && !background::changed(&before, || text_length(h), pause)
    {
        return Err(background::TYPE_NOT_LANDED.into());
    }
    Ok("pid-events")
}

fn input(r: &Record) -> Option<INPUT> {
    Some(match *r {
        Record::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Sleep { .. } => return None,
    })
}

/// One SendInput call; returns how many records Windows accepted.
fn send(records: &[Record]) -> usize {
    let inputs: Vec<INPUT> = records.iter().filter_map(input).collect();
    if inputs.is_empty() {
        return records.len();
    }
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
}

/// Windows lets only the program with the latest input change the window in
/// front: an empty mouse record, which moves and presses nothing.
pub fn allow_foreground() {
    let nothing = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwExtraInfo: EXTRA_INFO,
                ..Default::default()
            },
        },
    };
    // SAFETY: one fully initialized INPUT record.
    unsafe { SendInput(&[nothing], size_of::<INPUT>() as i32) };
}

/// The virtual screen and the foreground thread's keyboard layout.
fn screen_and_layout() -> (keys::VirtualScreen, HKL) {
    // SAFETY: system metrics and the foreground thread's layout are plain reads.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ];
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        (screen, GetKeyboardLayout(thread))
    }
}

fn layout_fn(layout: HKL) -> impl Fn(char) -> Option<i16> {
    move |c| {
        let mut units = [0u16; 2];
        // SAFETY: VkKeyScanExW is a pure lookup in the layout.
        (c.encode_utf16(&mut units).len() == 1).then(|| unsafe { VkKeyScanExW(units[0], layout) })
    }
}

impl WinInput {
    pub fn gliding(ms: u64) -> Self {
        WinInput {
            glide_ms: ms,
            ..WinInput::default()
        }
    }

    fn drive(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        // SAFETY: GetAsyncKeyState only reads key state.
        keys::modifier_guard(
            &|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0,
            &keys::held_vks(&self.held),
        )?;
        let user_input = monitor::user_input_count;
        let before = user_input();
        Self::on_target(events, target)?;
        let (screen, front_layout) = screen_and_layout();
        // Private mode jumps: a glide could cross other apps.
        if self.glide_ms > 0
            && target.is_none()
            && let Some(PlannedEvent::MouseMove { x, y }) = events.first()
        {
            let mut at = POINT::default();
            // SAFETY: valid out pointer.
            let known = unsafe { GetCursorPos(&mut at) }.is_ok();
            let path = keys::glide_path((at.x as f64, at.y as f64), (*x, *y), self.glide_ms);
            for (x, y) in path.into_iter().filter(|_| known) {
                send(&keys::records(&[PlannedEvent::MouseMove { x, y }], screen)?);
                std::thread::sleep(Duration::from_millis(keys::GLIDE_STEP_MS));
                if user_input() != before {
                    return Err("interrupted: user input while the pointer moved".into());
                }
            }
        }
        let layout = self.held_layout.for_batch(front_layout);
        // Checked again before each typed character after the first (#939
        // review): Esc, a takeover, a held modifier or another window in
        // front stops the line within one pause.
        // SAFETY: GetAsyncKeyState only reads key state.
        let modifiers =
            |held: &Held| keys::modifier_guard(&|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0, &keys::held_vks(held));
        // SAFETY: a plain read.
        let front = || unsafe { GetForegroundWindow() }.0 as isize;
        let on_target = |w: isize| target.is_none_or(|t| owned_by(HWND(w as *mut _), t));
        let mut watch = keys::TypingWatch::new(&user_input, &modifiers, &front, &on_target);
        let driven = keys::drive(
            events,
            screen,
            &layout_fn(layout),
            &mut self.held,
            &mut send,
            &mut |ms| std::thread::sleep(Duration::from_millis(ms)),
            &mut |ms, held| {
                std::thread::sleep(Duration::from_millis(ms));
                watch.check(held)
            },
        );
        self.held_layout.after_batch(&self.held, layout);
        driven?;
        Ok("hid-events")
    }

    fn on_target(events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<(), String> {
        if let Some(target) = target {
            // Private mode: the pointer and the keys stay on the bound app,
            // as in background mode. Checked before anything is sent.
            let mut cursor = POINT::default();
            // SAFETY: plain reads; results are checked before use.
            let (cursor, front) = unsafe {
                let _ = GetCursorPos(&mut cursor);
                (cursor, GetForegroundWindow())
            };
            let on_target = |x: f64, y: f64| {
                // SAFETY: a plain query; the window is checked against the target.
                owned_by(
                    unsafe {
                        WindowFromPoint(POINT {
                            x: x.floor() as i32,
                            y: y.floor() as i32,
                        })
                    },
                    target,
                )
            };
            keys::require_on_target(
                events,
                (cursor.x as f64, cursor.y as f64),
                &on_target,
                owned_by(front, target),
            )?;
        }
        Ok(())
    }
}

impl Input for WinInput {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match mode {
            Mode::Background => background(events, target.ok_or("no_target_app")?, self.looked_at.take()),
            Mode::Drive => self.drive(events, target),
            Mode::DryRun | Mode::Guide => Err("bad_command: nothing is posted in this mode".into()),
        }
    }

    fn field(&mut self, mode: Mode, target: Option<TargetBinding>) -> Field {
        let window = input_window(mode, target).map(|h| h.0 as isize);
        self.looked_at = window.filter(|_| mode == Mode::Background);
        let of = self.looked_at;
        field_in(window, move |uia| match of {
            // SAFETY: COM is initialized on the reading thread; a plain read.
            Some(h) => unsafe { uia.ElementFromHandle(probe::hwnd(h)) },
            // SAFETY: as above.
            None => unsafe { uia.GetFocusedElement() },
        })
    }

    fn field_at(&mut self, mode: Mode, target: Option<TargetBinding>, at: Point) -> Field {
        let at = pixel(at);
        let window = match mode {
            Mode::Background => input_window(mode, target),
            // SAFETY: plain window reads.
            _ => Some(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }).filter(|h| !h.is_invalid()),
        };
        field_in(window.map(|h| h.0 as isize), move |uia| {
            // SAFETY: COM is initialized on the reading thread; plain reads.
            unsafe {
                let hit = uia.ElementFromPoint(at)?;
                // A password box may hold parts of its own: the box counts.
                let walker = uia.ControlViewWalker()?;
                let mut above = hit.clone();
                for _ in 0..4 {
                    if above.CurrentIsPassword()?.as_bool() {
                        return Ok(above);
                    }
                    let Ok(parent) = walker.GetParentElement(&above) else {
                        break;
                    };
                    above = parent;
                }
                Ok(hit)
            }
        })
    }

    fn command(&mut self, at: Option<Point>, menu: bool) -> Command {
        let menu = menu || in_menu();
        let at = at.map(pixel);
        let name = ask_app(move || {
            // SAFETY: COM is initialized on the reading thread; plain reads.
            unsafe {
                let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
                let mut item = match at {
                    Some(at) => uia.ElementFromPoint(at),
                    None => uia.GetFocusedElement(),
                }
                .ok()?;
                // The hit may be the text or picture inside the item.
                let walker = uia.ControlViewWalker().ok()?;
                for _ in 0..3 {
                    let kind = item.CurrentControlType().ok()?;
                    if [
                        UIA_MenuItemControlTypeId,
                        UIA_ButtonControlTypeId,
                        UIA_SplitButtonControlTypeId,
                    ]
                    .contains(&kind)
                    {
                        break;
                    }
                    if !item.CurrentName().ok()?.is_empty() && is_paste(&item.CurrentName().ok()?.to_string()) {
                        break;
                    }
                    let Ok(parent) = walker.GetParentElement(&item) else {
                        break;
                    };
                    item = parent;
                }
                let kind = item.CurrentControlType().ok()?;
                Some((kind, item.CurrentName().ok()?.to_string()))
            }
        });
        match name {
            // The words "Paste ..." of a page or a document are no command.
            Some((kind, name))
                if is_paste(&name) && kind != UIA_DocumentControlTypeId && kind != UIA_EditControlTypeId =>
            {
                Command::Paste
            }
            Some((_, name)) if !(menu && name.is_empty()) => Command::Other,
            _ if menu => Command::Unknown,
            _ => Command::Other,
        }
    }

    fn cell(&mut self, mode: Mode, target: Option<TargetBinding>) -> Option<String> {
        let sheet = super::excel::sheet_window(input_window(mode, target)?)?.0 as isize;
        let address = ask_app(move || super::excel::active_cell(sheet).ok())?;
        Some(format!("{:016x}", self.cells.hash_one((sheet, address))))
    }

    fn read_focus(&mut self) -> Option<FocusRead> {
        let (tx, read) = channel();
        // Its own thread: an app that hangs holds only this read up, and the
        // session starts no other until it is over.
        std::thread::spawn(move || {
            // SAFETY: this thread's own COM apartment, released below.
            if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() {
                let _ = tx.send(focused_field());
                // SAFETY: pairs the CoInitializeEx above; no COM object is left.
                unsafe { CoUninitialize() };
            }
        });
        Some(read)
    }

    fn pointer(&self) -> Point {
        let mut p = POINT::default();
        // SAFETY: fills one POINT; it stays 0,0 when that fails.
        let _ = unsafe { GetCursorPos(&mut p) };
        Point {
            x: f64::from(p.x),
            y: f64::from(p.y),
        }
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn open(&mut self, target: &freefall_client_core::open::OpenTarget) -> Result<String, String> {
        super::launch::open(target)
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::release_records)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::let_go_records)
    }
}

/// How long an app has to say what its field is.
const FIELD_ANSWERS: Duration = Duration::from_millis(300);

/// The field `find` gives, in `window`. Unknown when any step fails.
fn field_in(
    window: Option<isize>,
    find: impl FnOnce(&IUIAutomation) -> windows::core::Result<IUIAutomationElement> + Send + 'static,
) -> Field {
    let unknown = Field {
        secret: Secret::Unknown,
        window: window.unwrap_or(0),
        id: Vec::new(),
    };
    if unknown.window == 0 {
        return unknown;
    }
    let read = move || {
        // SAFETY: COM is initialized on the reading thread.
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
        secret_and_id(&find(&uia).ok()?).ok()?
    };
    match ask_app(read) {
        Some((secret, id)) => Field {
            secret: if secret { Secret::Yes } else { Secret::No },
            id,
            ..unknown
        },
        None => unknown,
    }
}

fn pixel(at: Point) -> POINT {
    POINT {
        x: at.x.floor() as i32,
        y: at.y.floor() as i32,
    }
}

/// Whether the window in front shows a classic menu, whatever UI Automation says.
fn in_menu() -> bool {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries; fills one struct.
    unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(GetForegroundWindow(), None), &mut gui) }.is_ok()
        && (gui.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE)).0 != 0
}

/// Whether a field hides what is typed, and which one it is. Any step that
/// fails is an error, never a no; a menu is no field: None.
fn secret_and_id(field: &IUIAutomationElement) -> windows::core::Result<Option<(bool, Vec<i32>)>> {
    // SAFETY: COM is initialized on this thread; plain property reads. The
    // array is ours: read within its bounds, then freed.
    unsafe {
        let kind = field.CurrentControlType()?;
        if kind == UIA_MenuItemControlTypeId || kind == UIA_MenuControlTypeId {
            return Ok(None);
        }
        let secret = field.CurrentIsPassword()?.as_bool();
        // Some controls have no identity: text may still go there, but no yes.
        let Ok(array) = field.GetRuntimeId() else {
            return Ok(Some((secret, Vec::new())));
        };
        let read = || -> windows::core::Result<Vec<i32>> {
            (SafeArrayGetLBound(array, 1)?..=SafeArrayGetUBound(array, 1)?)
                .map(|i| {
                    let mut n = 0i32;
                    SafeArrayGetElement(array, &i, (&raw mut n).cast())?;
                    Ok(n)
                })
                .collect()
        };
        let id = read();
        let _ = SafeArrayDestroy(array);
        Ok(Some((secret, id?)))
    }
}

/// The role of the text field with keyboard focus. None for anything else (a
/// button, a list, a web page: a read-only document) and for a password.
fn focused_field() -> Option<String> {
    // SAFETY: COM is initialized on this thread; plain property reads.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let field = uia.GetFocusedElement().ok()?;
        let role = role(field.CurrentControlType().ok()?.0);
        if !matches!(role, "field" | "combobox" | "document") || field.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        let value: IUIAutomationValuePattern = field.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
        (!value.CurrentIsReadOnly().ok()?.as_bool()).then(|| role.to_string())
    }
}

type Records = fn(&Held, keys::VirtualScreen, &dyn Fn(char) -> Option<i16>) -> Vec<keys::Record>;

impl WinInput {
    fn release_with(&mut self, records_for: Records) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.held.names();
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_release(front_layout);
        let records = records_for(&self.held, screen, &layout_fn(layout));
        // Forget them either way: retrying a blocked release would only repeat.
        self.held.clear();
        if send(&records) < records.len() {
            return Err(format!("input: Windows blocked releasing {}", names.join(", ")));
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, ES_PASSWORD, MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE,
        WINDOW_STYLE, WS_POPUP,
    };
    use windows::core::w;

    use super::*;

    /// Real Windows controls: a password box, a plain one, one whose app
    /// hangs and one that is gone.
    #[test]
    fn windows_tells_a_password_box_and_a_hung_app_tells_nothing() {
        let edit = |style: i32| {
            // SAFETY: a system class; destroyed below.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    None,
                    WS_POPUP | WINDOW_STYLE(style as u32),
                    0,
                    0,
                    100,
                    20,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let look = |h: HWND, answers: bool| {
            let (of, (tx, read)) = (h.0 as isize, channel());
            std::thread::spawn(move || {
                // SAFETY: this thread's own COM apartment, kept to its end.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let said = || -> windows::core::Result<Option<(bool, Vec<i32>)>> {
                    // SAFETY: COM is initialized just above; a plain read.
                    unsafe {
                        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                        secret_and_id(&uia.ElementFromHandle(probe::hwnd(of))?)
                    }
                };
                let _ = tx.send(said().ok().flatten());
            });
            let end = std::time::Instant::now() + Duration::from_secs(if answers { 10 } else { 1 });
            while std::time::Instant::now() < end {
                if let Ok(said) = read.try_recv() {
                    return said;
                }
                if answers {
                    let mut m = MSG::default();
                    // SAFETY: this thread's own messages.
                    unsafe {
                        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                            DispatchMessageW(&m);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        };
        let (secret, plain) = (edit(ES_PASSWORD), edit(0));
        let (a, b) = (look(secret, true).unwrap(), look(plain, true).unwrap());
        assert!(a.0, "the password box");
        assert!(!b.0, "the plain box");
        assert_ne!(a.1, b.1, "two fields, two identities");
        assert_eq!(look(secret, true).unwrap(), a, "the same field again");
        assert_ne!(
            look(secret, false).map(|f| f.0),
            Some(false),
            "a hung app is never a plain box"
        );
        // SAFETY: our own windows.
        unsafe {
            let _ = DestroyWindow(secret);
            let _ = DestroyWindow(plain);
        }
        assert_eq!(look(secret, true), None, "a window that is gone");
    }
}
