//! The Win32 shell of `freefall-app` (decisions in `crate::app`): the window
//! with the ask field, the notification-area icon, the pill (listening,
//! working, questions, results), the companion, push to talk (WASAPI) and keys in Credential Manager. One worker
//! thread owns the brain session; the window thread only draws and asks.

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::protocol::{BrainEvent, Mode};
use freefall_client_core::safety::ConfirmPolicy;
use freefall_client_core::session::{Client, ClientConfig};
use freefall_client_core::transport::{AudioLine, WsTransport};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateBitmap, CreateDIBSection, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_EDITCONTROL, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteObject, Ellipse, EndPaint, FillRect, GetDC, GetMonitorInfoW, GetStockObject, HBRUSH, HDC,
    InvalidateRect, LineTo, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, MoveToEx, NULL_BRUSH,
    PAINTSTRUCT, PS_SOLID, Polygon, Polyline, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_UPDATENOW, Rectangle, RedrawWindow,
    ReleaseDC, RoundRect, SelectObject, SetBkColor, SetTextColor, SetWindowRgn,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::Media::Speech::{
    ISpVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SPRS_DONE, SPVOICESTATUS, SpVoice,
};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Controls::RichEdit::{
    CFE_BOLD, CFM_BOLD, CFM_COLOR, CHARFORMATW, EM_EXLIMITTEXT, EM_SETCHARFORMAT, SCF_SELECTION,
};
use windows::Win32::UI::Controls::{
    BPBF_COMPATIBLEBITMAP, BeginBufferedPaint, DRAWITEMSTRUCT, EM_LIMITTEXT, EM_REPLACESEL, EM_SETCUEBANNER, EM_SETSEL,
    EndBufferedPaint,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, SetFocus, UnregisterHotKey,
    VK_CONTROL,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::app::{self, Settings, TargetChoice, ToUi, ToWorker};
use crate::brain;
use crate::journal;
use crate::lang::{self, tr};
use crate::pill::{Phase, Pill};
use crate::saved;
use crate::update::{self, Update};
use crate::win;
use crate::win::look::{self, Font, Kind, font, scale};
use freefall_client_core::owner;
use freefall_client_core::privacy::{self, CaptureScope, TargetBinding};

/// Between two pictures of the screen while a task runs: after each action the
/// brain waits for one that shows it.
const FRAME_GAP: Duration = Duration::from_millis(250);

const WM_WAKE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const ID_ASK: i32 = 101;
const ID_SEND: i32 = 1; // IDOK: Enter in the ask field sends (IsDialogMessage)
const ID_STOP: i32 = 102;
const ID_STATUS: i32 = 104;
const ID_HISTORY: i32 = 105;
const ID_MODEL: i32 = 106;
const ID_KEY: i32 = 107;
const ID_DRIVE: i32 = 108;
const ID_SAVE: i32 = 109;
const ID_PRIVATE: i32 = 110;
const ID_SPEAK: i32 = 111;
const ID_HINT: i32 = 112;
const ID_FOOT: i32 = 113;
const ID_TALK: i32 = 114;
const ID_SETTINGS: i32 = 115;
const ID_BACK: i32 = 116;
const ID_KEY_STATE: i32 = 117;
const ID_LANGUAGE: i32 = 130;
const ID_POINTER: i32 = 131;
const ID_INSTRUCTIONS: i32 = 132;
const ID_PLAN: i32 = 133;
const ID_LIVE: i32 = 134;
const ID_MUTE: i32 = 135;
const ID_LIVE_MINUTES: i32 = 136;
const ID_TALK_KEYS: i32 = 137;
const ID_UPDATE_CHECK: i32 = 138;
const ID_TASKS: i32 = 139;
const ID_UPDATE: i32 = 140;
const ID_LOG: i32 = 141;
const ID_LOOK: i32 = 142;
const ID_LOCAL_VOICE: i32 = 143;
/// The mode buttons, in the order of MODES.
const ID_MODES: i32 = 120;
const MODES: [Mode; 4] = [Mode::DryRun, Mode::Background, Mode::Guide, Mode::Drive];
const ID_NOW: i32 = 201;
const ID_CANCEL: i32 = 202;
const ID_TALK_SEND: i32 = 203;
const ID_ALLOW_TASK: i32 = 204;
const ID_CORRECT: i32 = 205;
const ID_RESUME: i32 = 206;
const ID_PILL_FIELD: i32 = 207;
const ID_KEEP: i32 = 208;
const ID_QUIT: usize = 301;
const ID_OPEN: usize = 302;
const TIMER_TALK: usize = 1;
const TIMER_COUNTDOWN: usize = 2;
const TIMER_PILL: usize = 3;
const TIMER_PILL_END: usize = 4;
const TIMER_GLIDE: usize = 5;
const TIMER_UPDATE: usize = 6;
/// Freefall's pointer and its label, at 100 %.
const POINTER_SIZE: [i32; 2] = [360, 44];
const HOTKEY_TALK: i32 = 1;
const KEY: COLORREF = COLORREF(0x00FF00FF); // magenta: transparent in the companion

/// The window thread's state (Win32 window procedures are free functions).
struct Ui {
    main: HWND,
    overlay: HWND,
    /// Guide ink, a click-through window over the whole virtual screen.
    ink: HWND,
    inks: Vec<app::Ink>,
    pill_window: HWND,
    pill: Pill,
    /// The controls of the home page and of the settings page.
    pages: [Vec<HWND>; 2],
    worker: ToWorkerThread,
    from_worker: Receiver<ToUi>,
    settings: Settings,
    /// The talk keys that work, as a place in `app::TALK_KEYS`.
    talk_keys: Option<usize>,
    saved: saved::Tasks,
    /// The last task that ended well, unless it is saved.
    last_task: Option<String>,
    /// `freefall update` runs: true for a download.
    updating: Option<bool>,
    /// What the settings' update button says while no update is known.
    look: &'static str,
    /// Downloaded and proved, ready to install.
    update: Option<Update>,
    /// Quit to install it.
    install: bool,
    /// The ChatGPT sign-in, a command about it at work, and the stdin that
    /// keeps a sign-in going (closing it cancels).
    plan: app::Plan,
    plan_busy: bool,
    plan_stdin: Option<std::process::ChildStdin>,
    /// The download of the voice for this PC, while it runs (closing its
    /// stdin cancels it); and it is ready, but a task still runs.
    voice_stdin: Option<std::process::ChildStdin>,
    voice_waits: bool,
    /// The last download: news of an earlier, cancelled one is dropped.
    voice_run: u32,
    talking: Option<Arc<AtomicBool>>,
    /// The same, once the keys are let go: it still records for `TAIL`.
    ending: Option<Arc<AtomicBool>>,
    /// The microphone of Live voice, while it is on.
    live_mic: Option<Arc<AtomicBool>>,
    /// Its last recorder: the next one waits until this one has let go.
    live_recorder: Option<std::thread::JoinHandle<()>>,
    live_line: LiveLine,
    /// Since when Live voice runs, for the daily limit.
    live_since: Option<Instant>,
    /// The last window in front that was not Freefall's.
    front: Option<isize>,
    /// Text to speak, or None to stop speaking.
    voice: Sender<Option<String>>,
    post: Arc<dyn Fn(ToUi) + Send + Sync>,
    pending: Option<(Sender<Option<bool>>, Instant, String)>,
    /// Questions already answered for the rest of the task (Allow for this
    /// task), each with the window that was in front.
    allowed: Vec<(app::Grant, (isize, String))>,
    point: Option<([f64; 2], String)>,
    /// Where Freefall's drawn pointer is now, on its way to `point`.
    pointer: [f64; 2],
}

/// What the pill's paint needs, apart from `Ui`: a paint can come while a
/// handler up the stack has that.
#[derive(Clone, Copy, Default, PartialEq)]
struct PillParts {
    phase: Phase,
    main: RECT,
    hint: RECT,
    /// The box behind the correction field (empty: none).
    field: RECT,
    tick: u32,
    dpi: u32,
}

thread_local! {
    static PILL: RefCell<(PillParts, String, String)> = RefCell::default();
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// The window state, unless a handler up the stack has it: setting a
/// control's text or a message box re-enters the window procedure, and those
/// nested notifications are skipped (worker messages wait in the channel).
fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut ui| ui.as_mut().map(f)))
}

fn settings_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Freefall")
            .join("app.txt"),
    )
}

/// Next to the settings; the brain reads it too (server/saved.py).
fn tasks_path() -> Option<PathBuf> {
    settings_path().map(|p| p.with_file_name("tasks.txt"))
}

fn load_settings() -> Settings {
    let mut s = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| Settings::parse(&t))
        .unwrap_or_default();
    if s.language.is_empty() {
        // SAFETY: a plain read.
        s.language = app::language_of(unsafe { GetUserDefaultUILanguage() }).into();
    }
    s
}

fn save_settings(s: &Settings) {
    let _ = write_whole(settings_path(), &s.format());
}

/// Whole or not at all: it holds what the person agreed to, or saved.
fn write_whole(path: Option<PathBuf>, text: &str) -> std::io::Result<()> {
    let p = path.ok_or(std::io::ErrorKind::NotFound)?;
    let _ = p.parent().map(std::fs::create_dir_all);
    let new = p.with_extension("new");
    std::fs::write(&new, text).and_then(|_| std::fs::rename(&new, p))
}

// ------------------------------------------------------------ Credential Manager

fn credential_target(env: &str) -> HSTRING {
    HSTRING::from(format!("{}{env}", app::CREDENTIAL_PREFIX))
}

/// A saved key, read only to hand it to the brain this app starts.
pub fn read_key(env: &str) -> Option<String> {
    let target = credential_target(env);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: valid target string; the credential is freed with CredFree.
    unsafe {
        CredReadW(&target, CRED_TYPE_GENERIC, None, &mut cred).ok()?;
        let c = &*cred;
        // A credential written elsewhere may have no blob: no key.
        let key = (!c.CredentialBlob.is_null() && c.CredentialBlobSize > 0)
            .then(|| std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize))
            .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok());
        CredFree(cred as *const _);
        key
    }
}

fn write_key(env: &str, key: &str) -> Result<(), String> {
    let target = credential_target(env);
    let mut blob = key.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: windows::core::PWSTR(target.as_ptr() as *mut u16),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: every pointer in `cred` outlives the call.
    unsafe { CredWriteW(&cred, 0) }.map_err(|e| format!("Credential Manager: {e}"))
}

// ------------------------------------------------------------------- the brain

/// The brain for a session: the one the shared launcher (`brain::ensure_for`,
/// as `freefall-windows`) finds or starts. A brain it starts gets a fresh
/// owner token it must prove before any frame is sent, `--only-named-hosted`,
/// the saved model and its key, and, when an OpenAI key is saved, that key
/// and OpenAI speech named with `--stt` for push to talk; it stops when the
/// app exits.
/// A brain someone else started is used as it is, unverified, and said so.
fn ensure_brain(settings: &Settings, ui: &dyn Fn(ToUi)) -> Result<brain::Ensured, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    ui(ToUi::Status("Connecting to the brain".into()));
    let speech = if settings.local_voice {
        Some(app::LOCAL_SPEECH)
    } else {
        read_key("OPENAI_API_KEY").map(|_| app::SPEECH_MODEL)
    };
    let ensured = brain::ensure_for(
        app::BRAIN_URL,
        &exe,
        brain::START_WAIT,
        owner::from_env(app::BRAIN_URL),
        &|cmd: &mut Command| {
            cmd.arg("--provider").arg(&settings.model);
            for env in app::brain_key_envs(&settings.model) {
                if let Some(key) = read_key(env) {
                    cmd.env(env, key);
                }
            }
            if let Some(speech) = speech {
                cmd.arg("--stt").arg(speech);
            }
            cmd.arg("--stt-language").arg(&settings.language);
            if let Some(tasks) = tasks_path() {
                cmd.env("FREEFALL_SAVED_TASKS", tasks);
            }
            cmd.creation_flags(CREATE_NO_WINDOW);
        },
    )?;
    match &ensured.started {
        Some(started) => {
            started.notes().into_iter().for_each(|n| ui(ToUi::Note(n)));
            if speech == Some(app::SPEECH_MODEL) {
                ui(ToUi::Note(format!(
                    "Push to talk: your voice goes to OpenAI ({}) while you hold the talk keys.",
                    app::SPEECH_MODEL
                )));
            }
        }
        // It may send the sound of push to talk to OpenAI.
        None if settings.local_voice => {
            return Err("The voice on this PC works only with Freefall's own brain. Quit any other Freefall brain.".into());
        }
        None => ui(ToUi::Note(
            "brain not verified: this app did not start the brain. Quit any other Freefall brain to let the app start its own."
                .into(),
        )),
    }
    Ok(ensured)
}

// ------------------------------------------------------------------ the worker

/// The app a session works in (see `app::choose_target`), bound by pid and
/// start time like `--private`.
fn resolve_target(s: &Settings, front: Option<isize>) -> Result<Option<(TargetBinding, String)>, String> {
    match app::choose_target(s, front) {
        TargetChoice::None => Ok(None),
        TargetChoice::Named(name) => Ok(Some((win::find_target(&name)?, name))),
        TargetChoice::Front(h) => {
            let (pid, _) = win::probe::owner_of(win::probe::hwnd(h));
            let start_time = win::probe::start_time(pid).ok_or("The app you were using has closed.")?;
            let name = win::probe::image_path(pid)
                .map(|p| app::app_name(&p))
                .unwrap_or_default();
            Ok(Some((TargetBinding { pid, start_time }, name)))
        }
        TargetChoice::Missing => Err("Background works in the app you are using: click that app, then ask \
             again with the talk keys, or set an app for Private mode."
            .into()),
    }
}

/// Let the mouse through the pill (`on`), or not. Input Freefall sends must
/// reach the app under it, so the worker does this around each command; the
/// rest of the time the person can click its buttons.
fn pill_through(pill: isize, on: bool) {
    let h = HWND(pill as *mut _);
    let through = WS_EX_TRANSPARENT.0 as i32;
    // SAFETY: a style of our own window; one that is gone is refused.
    unsafe {
        let ex = GetWindowLongW(h, GWL_EXSTYLE);
        if ex != 0 && (ex & through != 0) != on {
            SetWindowLongW(h, GWL_EXSTYLE, ex ^ through);
        }
    }
}

/// End Live voice for certain: with its session, so that no late event of it
/// reaches the next one. A typed task keeps its session (`keep`) as long as
/// the brain can be told.
fn end_live(client: &mut Option<Client<WsTransport>>, keep: bool) -> Option<String> {
    let c = client.as_mut()?;
    let failed = if keep { c.live_stop().err() } else { None };
    if !keep || failed.is_some() {
        c.release_input();
        *client = None;
    }
    failed
}

/// Live voice's way to the brain, from when it is on: the worker opens it, the
/// microphone's thread uses it, so the voice never waits for an action.
type LiveLine = Arc<Mutex<Option<AudioLine>>>;

fn live_line(line: &LiveLine) -> std::sync::MutexGuard<'_, Option<AudioLine>> {
    line.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Owns the session: connects on the first ask, runs tasks, sends frames
/// while a task runs, and forwards what the window shows.
fn worker(
    rx: Receiver<ToWorker>,
    ui: impl Fn(ToUi) + Clone + 'static,
    mut settings: Settings,
    pill: isize,
    line: LiveLine,
) {
    if let Err(e) = win::init() {
        return ui(ToUi::Line(e));
    }
    let monitor = match win::monitor::Monitor::start() {
        Ok(m) => std::rc::Rc::new(m),
        Err(e) => {
            return ui(ToUi::Line(format!(
                "Esc twice is not available ({e}), so nothing runs."
            )));
        }
    };
    let mut brain: Option<brain::Ensured> = None;
    let mut client: Option<Client<WsTransport>> = None;
    let mut active = false;
    // The brain is at work on it (it can be held), and what the window knows of that.
    let mut planning = false;
    let mut told: Option<bool> = None;
    // Why a push to talk could not connect: its other chunks do not retry,
    // and it is said once the keys are let go.
    let mut talk_failed: Option<String> = None;
    // The window in front when the person last asked, and the app the session works in.
    let mut front: Option<isize> = None;
    let mut bound: Option<TargetBinding> = None;
    let mut last_frame = Instant::now();
    let mut began = Instant::now();
    let connect = |settings: &Settings,
                   brain: &mut Option<brain::Ensured>,
                   target: Option<&(TargetBinding, String)>|
     -> Result<Client<WsTransport>, String> {
        // Look again unless the brain is ours and still running.
        if brain
            .as_mut()
            .is_none_or(|b| b.started.as_mut().is_none_or(|s| s.exited().is_some()))
        {
            *brain = None; // stops a brain of ours that has exited
            *brain = Some(ensure_brain(settings, &ui)?);
        }
        let Some(ensured) = brain.as_ref() else {
            return Err("no brain".into());
        };
        let mut cfg = ClientConfig::new(crate::CLIENT_NAME);
        cfg.mode = settings.mode;
        cfg.drive_consent = settings.drive_allowed && settings.mode == Mode::Drive;
        cfg.confirm = ConfirmPolicy::Ask;
        cfg.steer = true;
        cfg.open = true; // Start menu apps and links, in Drive (the core checks)
        cfg.owner_token = ensured.owner_token.clone();
        let t = WsTransport::connect(&ensured.url, Duration::from_secs(5))?;
        let mut backends = win::backends(target.map(|(b, _)| *b), settings.mode == Mode::Background)?;
        backends.input = Box::new(win::input::WinInput::gliding(settings.pointer.ms()));
        if let Some((binding, name)) = target {
            let displays = backends.capture.displays();
            let display = match displays.as_slice() {
                [only] => only.id,
                _ => privacy::private_display(*binding, &displays, &backends.capture.windows()).unwrap_or(1),
            };
            cfg.scope = CaptureScope::Private {
                display,
                binding: *binding,
                name: name.clone(),
            };
        }
        let mut c = Client::new(cfg, t, backends);
        let m = monitor.clone();
        c.set_user_monitor(Box::new(move || m.drain()));
        let ask = ui.clone();
        c.set_confirm_asker(Box::new(move |r| {
            pill_through(pill, false); // its buttons answer
            let (tx, answer) = mpsc::channel();
            let seconds = app::confirm_wait(r.countdown_s, app::COUNTDOWN_S);
            ask(ToUi::Confirm {
                summary: r.summary.clone(),
                seconds,
                reply: tx,
            });
            answer
                .recv_timeout(Duration::from_secs_f64(seconds + 2.0))
                .unwrap_or(Some(false))
        }));
        let show = ui.clone();
        c.set_command_observer(Box::new(move |cmd, at, mapping| {
            pill_through(pill, true);
            journal::note("step", &format!("{} {}", cmd.cmd_id, cmd.line));
            match mapping.and_then(|m| app::ink(&cmd.line, &m)) {
                Some(ink) => show(ToUi::Ink(ink)),
                // Without the text it types: that can be private.
                None => show(ToUi::Point(
                    at,
                    cmd.line.split('"').next().unwrap_or_default().trim_end().into(),
                )),
            }
        }));
        let created = c.start(Duration::from_secs(5))?;
        if !settings.instructions.is_empty() {
            c.set_instructions(&settings.instructions)?;
        }
        ui(ToUi::Status(match target {
            Some((_, name)) => format!("Connected to {}; sharing and reading only {name}", created.brain),
            None => format!("Connected to {}; sharing the full screen", created.brain),
        }));
        Ok(c)
    };
    // Live acts or thinks: that is no silence, however long it takes.
    let mut at_work = false;
    // Live voice, from when it is asked for: the last word or step, dollars
    // so far, and when today's minutes end.
    let mut live: Option<(Instant, f64, Instant)> = None;
    // When the person last stopped (or began) speaking in Live.
    let mut spoke: Option<Instant> = None;
    let mut starts = app::LiveStarts::default();
    let live_off = |why: Option<String>| ui(ToUi::Live(app::Live::Off(why)));
    let mut pending = None; // taken while looking for more sound
    let mut sound = app::Sound::default();
    let mut turn: Option<Instant> = None;
    loop {
        if let Some(took) = turn.take().map(|t| t.elapsed()).filter(|t| t.as_millis() >= 500) {
            journal::note("app", &format!("busy for {} ms", took.as_millis()));
        }
        if client.as_ref().is_some_and(|c| c.lost()) {
            client = None; // said once, by the send that failed
            if std::mem::take(&mut active) {
                ui(ToUi::Idle);
            }
        }
        if client.is_none() {
            starts = Default::default(); // their answers went with the session
            if live.take().is_some() {
                live_off(None);
            }
        }
        let msg = match (pending.take(), &client) {
            (Some(m), _) => Some(m),
            (None, Some(_)) => rx.try_recv().ok(),
            (None, None) => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };
        let msg = msg.map(|m| {
            let (m, next) = app::merged(m, || rx.try_recv().ok());
            pending = next;
            m
        });
        turn = Some(Instant::now());
        match &msg {
            Some(ToWorker::Audio(pcm)) => sound.sent(pcm).iter().for_each(|l| journal::note("voice", l)),
            Some(ToWorker::AudioEnd(_)) => sound.end().iter().for_each(|l| journal::note("voice", l)),
            _ => {}
        }
        // (Re)connect when there is no session or it works in another app.
        let start = |client: &mut Option<Client<WsTransport>>,
                     brain: &mut Option<brain::Ensured>,
                     bound: &mut Option<TargetBinding>|
         -> Option<String> {
            let target = match resolve_target(&settings, front) {
                Ok(t) => t,
                Err(e) => {
                    *client = None;
                    return Some(e);
                }
            };
            if client.is_some() && *bound != target.as_ref().map(|(b, _)| *b) {
                *client = None;
            }
            if client.is_none() {
                match connect(&settings, brain, target.as_ref()) {
                    Ok(c) => {
                        *client = Some(c);
                        *bound = target.map(|(b, _)| b);
                    }
                    Err(e) => return Some(e),
                }
            }
            None
        };
        // The person sees why, and nothing is left "working".
        let failed = |e: String| {
            ui(ToUi::Line(e));
            ui(ToUi::Idle);
        };
        // The microphone fills the queue faster than one message each wait.
        let wait = Duration::from_millis(if msg.is_some() { 0 } else { 50 });
        match msg {
            Some(ToWorker::Quit) => break,
            Some(ToWorker::Target(h)) => front = h,
            // A correction stays in the session, and the app, of its task.
            Some(ToWorker::Task(text)) if active && client.is_some() => {
                if let Some(c) = client.as_mut()
                    && let Err(e) = c.send_text(&text)
                {
                    ui(ToUi::Line(e));
                }
            }
            Some(ToWorker::Pause) => {
                if let Some(c) = client.as_mut() {
                    // Before the brain is at work there is nothing to hold yet.
                    if active
                        && (planning || c.held().is_some())
                        && let Err(e) = c.pause(false)
                    {
                        ui(ToUi::Line(e));
                    }
                    told = c.held();
                    ui(ToUi::Held(told));
                }
            }
            Some(ToWorker::Resume) => {
                if let Some(c) = client.as_mut()
                    && let Err(e) = c.resume()
                {
                    ui(ToUi::Line(e));
                }
            }
            Some(ToWorker::Task(text)) => {
                if let Some(e) = start(&mut client, &mut brain, &mut bound) {
                    failed(e);
                } else if let Some(c) = client.as_mut() {
                    match c.capture_once().and_then(|_| c.send_text(&text)) {
                        Ok(()) => {
                            (active, planning) = (true, false);
                            (last_frame, began) = (Instant::now(), Instant::now());
                        }
                        Err(e) => {
                            failed(e);
                            client = None;
                        }
                    }
                }
            }
            Some(ToWorker::Live(Some(left))) => {
                let asked = Instant::now();
                let model = if settings.local_voice {
                    app::LOCAL_LIVE
                } else {
                    app::LIVE_MODEL
                };
                let started = match start(&mut client, &mut brain, &mut bound) {
                    Some(e) => Err(e),
                    None => client
                        .as_mut()
                        .map_or(Ok(()), |c| c.capture_once().and_then(|_| c.live_start(model))),
                };
                journal::note(
                    "app",
                    &format!("brain ready for Live in {} ms", asked.elapsed().as_millis()),
                );
                match started {
                    Ok(()) => {
                        starts.asked();
                        (live, at_work) = (Some((Instant::now(), 0.0, Instant::now() + left)), false);
                    }
                    Err(e) => live_off(Some(e)),
                }
            }
            Some(ToWorker::Live(None)) => {
                // The window ended it already, and can have begun the next one:
                // "Live is off" is no news now, nor when the brain says it.
                let on = live.take().is_some();
                *live_line(&line) = None;
                if let Some(e) = end_live(&mut client, active || !on) {
                    ui(ToUi::Line(e));
                }
                if on && !active {
                    ui(ToUi::Idle); // with what it had handed to the planner
                }
            }
            Some(ToWorker::Audio(pcm)) => {
                if client.is_none() && talk_failed.is_none() {
                    talk_failed = start(&mut client, &mut brain, &mut bound);
                }
                if let Some(c) = client.as_mut()
                    && let Err(e) = c.send_audio(&pcm)
                {
                    ui(ToUi::Line(e));
                }
            }
            Some(ToWorker::AudioEnd(pointer)) => {
                match (talk_failed.take(), client.as_mut()) {
                    (Some(e), _) => failed(e),
                    (None, Some(c)) => match c.capture_once().and_then(|_| c.end_audio(pointer)) {
                        Ok(()) if active => {} // it corrects the running task
                        Ok(()) => {
                            (active, planning) = (true, false);
                            (last_frame, began) = (Instant::now(), Instant::now());
                        }
                        Err(e) => failed(e),
                    },
                    // Let go before the microphone gave anything.
                    (None, None) => ui(ToUi::Idle),
                }
            }
            Some(ToWorker::Stop) => {
                // A new session: what was queued never runs, held keys are let go.
                if let Some(mut c) = client.take() {
                    c.release_input();
                }
                active = false;
                live = None; // the window ended it already: said now, it would end the next one
                ui(ToUi::Idle);
                ui(ToUi::Status("Stopped".into()));
            }
            Some(ToWorker::Mode(m)) => {
                settings.mode = m;
                (client, live) = (None, None); // the window ended Live already
                if std::mem::take(&mut active) {
                    ui(ToUi::Idle); // the task ended with its session
                }
            }
            Some(ToWorker::Reconfigure(s)) => {
                let restart = s.model != settings.model
                    || s.language != settings.language
                    || s.local_voice != settings.local_voice;
                settings = *s;
                (client, live) = (None, None);
                if std::mem::take(&mut active) {
                    ui(ToUi::Idle);
                }
                if restart {
                    brain = None; // its job ends the old brain
                }
            }
            None => {}
        }
        let Some(c) = client.as_mut() else {
            told = None;
            continue;
        };
        let step = c
            .poll_user()
            .and_then(|_| c.resume_when_still())
            .and_then(|_| c.pump(wait));
        pill_through(pill, false);
        for line in c.log.drain(..) {
            journal::note("app", &line);
        }
        for r in c.results.drain(..) {
            let how = r.error.as_deref().unwrap_or("done");
            journal::note("step", &format!("{} {how}", r.cmd_id));
        }
        if c.stopped() {
            if let Some(ms) = win::monitor::since_escape() {
                journal::note("app", &format!("input blocked {ms} ms after Esc"));
            }
            ui(ToUi::Held(None));
            ui(ToUi::Halted("Stopped: Esc pressed twice".into()));
            client = None;
            active = false;
            continue;
        }
        match step {
            Ok(Some(event)) => {
                if let BrainEvent::Label(l) = &event
                    && matches!(l.label.as_str(), "Thinking" | "Working")
                {
                    planning = true;
                }
                if let BrainEvent::TaskUpdated(t) = &event {
                    journal::note("task", &format!("{} #{}: {}", t.state, t.task_id, t.title));
                }
                match &event {
                    // About a session that the person has already replaced.
                    BrainEvent::LiveState(l) if !starts.news(l) => continue,
                    // Ended while it connected: the brain had nothing to stop yet.
                    BrainEvent::LiveState(l) if l.on && live.is_none() => {
                        if c.live_stop().is_err() {
                            client = None;
                            active = false;
                        }
                        continue;
                    }
                    BrainEvent::LiveState(l) if l.on => *live_line(&line) = Some(c.audio_line()),
                    // Ended by the brain, which drops the sound still on its way.
                    BrainEvent::LiveState(_) => {
                        live = None;
                        *live_line(&line) = None;
                    }
                    BrainEvent::LiveUsage(u) => {
                        if let Some((_, usd, _)) = live.as_mut() {
                            *usd = u.cost_usd;
                        }
                    }
                    _ => {}
                }
                let news = match &event {
                    BrainEvent::LiveState(_) => true,
                    BrainEvent::LiveTranscript(t) => !t.text.trim().is_empty(),
                    BrainEvent::Label(l) => {
                        at_work = matches!(l.label.as_str(), "Thinking" | "Working");
                        true
                    }
                    BrainEvent::LiveActivity(_) => true, // speech starts or ends
                    _ => false,
                };
                if news && let Some((heard, ..)) = live.as_mut() {
                    *heard = Instant::now();
                }
                if matches!(&event, BrainEvent::LiveActivity(_)) {
                    spoke = Some(Instant::now());
                }
                if let BrainEvent::TaskUpdated(t) = &event
                    && t.state == "done"
                    && live.is_none()
                {
                    ui(ToUi::Finished(t.title.clone()));
                }
                match app::describe(&event) {
                    Some(ToUi::Live(app::Live::Text {
                        mine: false,
                        text,
                        done: true,
                    })) if !text.trim().is_empty() => {
                        let took = spoke.take().map(|s| format!(" ({:.0} s)", s.elapsed().as_secs_f64()));
                        let text = format!("{}{}", text.trim(), took.unwrap_or_default());
                        ui(ToUi::Live(app::Live::Text {
                            mine: false,
                            text,
                            done: true,
                        }));
                    }
                    Some(u) => ui(app::timed(u, began.elapsed())),
                    None => {}
                }
                if app::task_ended(&event, c.labels.len(), planning) {
                    active = false; // frames only while a task runs
                    ui(ToUi::Idle);
                }
            }
            Ok(None) => {}
            Err(e) => {
                failed(e);
                client = None;
                active = false;
                continue;
            }
        }
        if let Some(c) = client.as_ref()
            && c.held() != told
        {
            told = c.held();
            ui(ToUi::Held(told));
        }
        if let Some(why) = live.and_then(|(heard, usd, ends)| {
            let left = ends.saturating_duration_since(Instant::now());
            let quiet = if at_work { Duration::ZERO } else { heard.elapsed() };
            app::live_over(quiet, left, usd)
        }) {
            live = None;
            end_live(&mut client, active);
            if client.is_none() {
                active = false;
                ui(ToUi::Idle);
            }
            live_off(Some(why));
        }
        if (active || live.is_some()) && last_frame.elapsed() >= FRAME_GAP {
            let began = Instant::now();
            if let Some(c) = client.as_mut()
                && let Err(e) = c.capture_once()
            {
                ui(ToUi::Line(e));
            }
            last_frame = Instant::now();
            if (last_frame - began).as_millis() >= 250 {
                journal::note(
                    "app",
                    &format!("a picture took {} ms", (last_frame - began).as_millis()),
                );
            }
        }
    }
    drop(brain);
}

// ------------------------------------------------------------ spoken replies

/// The Windows voice speaks, or its echo can still be in the room.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Speak replies with the Windows voice (SAPI): on this computer, no network.
/// Each reply is queued after the last; `None` stops at once.
fn speaker(rx: Receiver<Option<String>>) {
    // SAFETY: a COM object used on this thread only.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(voice) = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) else {
            return;
        };
        let mut last = Instant::now(); // that it was heard
        loop {
            let msg = if SPEAKING.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let mut now = SPVOICESTATUS::default();
                        let known = voice.GetStatus(&mut now, std::ptr::null_mut()).is_ok();
                        if known && now.dwRunningState != SPRS_DONE.0 as u32 {
                            last = Instant::now();
                        } else if last.elapsed() >= Duration::from_millis(400) {
                            SPEAKING.store(false, Ordering::Relaxed);
                        }
                        continue;
                    }
                    other => other.ok(),
                }
            } else {
                rx.recv().ok()
            };
            let Some(msg) = msg else { return };
            let _ = match msg {
                Some(text) => {
                    last = Instant::now();
                    SPEAKING.store(true, Ordering::Relaxed);
                    voice.Speak(&HSTRING::from(text), (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32, None)
                }
                None => voice.Speak(PCWSTR::null(), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32, None),
            };
        }
    }
}

// --------------------------------------------------------------- push to talk

/// Record the default microphone as PCM16 24 kHz mono (Windows converts)
/// until `stop`, handing what it hears to `sink`; `on` with the first sound
/// (a Bluetooth headset can take seconds to give it).
fn record(stop: Arc<AtomicBool>, on: impl FnOnce(), mut sink: impl FnMut(Vec<u8>)) -> Result<(), String> {
    let e = |what: &'static str| move |err: windows::core::Error| format!("microphone: {what}: {err}");
    let mut step = Instant::now();
    let mut took = move || std::mem::replace(&mut step, Instant::now()).elapsed().as_millis();
    // SAFETY: COM calls on this thread's apartment; buffers are read only
    // between GetBuffer and ReleaseBuffer.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(e("devices"))?;
        let device = devices
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(e("no microphone"))?;
        let found = took();
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(e("activate"))?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: 24_000,
            nAvgBytesPerSec: 48_000,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                10_000_000, // a second, in 100 ns units: what `sink` may take
                0,
                &format,
                None,
            )
            .map_err(e("format"))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(e("capture"))?;
        let opened = took();
        if stop.load(Ordering::Relaxed) {
            return Ok(()); // ended while Windows got the microphone ready
        }
        client.Start().map_err(e("start"))?;
        let started = took();
        journal::note(
            "voice",
            &format!("microphone: found in {found} ms, opened in {opened} ms, started in {started} ms"),
        );
        let mut on = Some(on);
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
            let mut heard = Vec::new();
            while capture.GetNextPacketSize().map_err(e("read"))? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(e("read"))?;
                let bytes = frames as usize * 2;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    heard.resize(heard.len() + bytes, 0);
                } else {
                    heard.extend_from_slice(std::slice::from_raw_parts(data, bytes));
                }
                capture.ReleaseBuffer(frames).map_err(e("read"))?;
            }
            if !heard.is_empty() {
                if let Some(on) = on.take() {
                    journal::note("voice", &format!("microphone: first sound after {} ms", took()));
                    on();
                }
                sink(heard);
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

/// Remember the app in front, unless it is one of Freefall's own windows or
/// the shell (a tray click puts the taskbar in front).
fn note_front(ui: &mut Ui) {
    // SAFETY: a plain query.
    note_window(ui, unsafe { GetForegroundWindow() });
}

fn note_window(ui: &mut Ui, h: HWND) {
    let own = [ui.main, ui.pill_window, ui.overlay];
    let mut buf = [0u16; 256];
    // SAFETY: plain window queries; a stale handle gives an empty class.
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if !h.0.is_null()
        && !own.contains(&h)
        && unsafe { GetAncestor(h, GA_ROOTOWNER) } != ui.main
        && !app::shell_surface(&class)
    {
        ui.front = Some(h.0 as isize);
    }
}

/// Follows the app in front as the person switches, so the app they were
/// in is known when they click the tray icon or press the talk keys.
extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
    with_ui(|ui| note_window(ui, h));
}

/// Record until the talk keys are let go, or, started with the Talk button
/// (`click`), until a button ends it.
fn talk_start(ui: &mut Ui, click: bool) {
    if ui.talking.is_some() {
        return;
    }
    if ui.pill.live().is_some() {
        return set_text(ui.main, ID_STATUS, "Live is on: just speak");
    }
    note_front(ui);
    if ui.pill.busy() {
        hold(ui); // at once: what they say corrects the task
    }
    if ui.settings.needs_disclosure(read_key("OPENAI_API_KEY").is_some()) {
        // Nothing is recorded before the person accepts; they press the keys again.
        if disclosed(ui) {
            append_history(ui.main, "Talk again: nothing was recorded yet.");
        }
        return;
    }
    let _ = ui.voice.send(None); // the talk keys stop a spoken reply, as on macOS
    let _ = ui.worker.send(ToWorker::Target(ui.front));
    let stop = Arc::new(AtomicBool::new(false));
    let (flag, sink) = (stop.clone(), ui.worker.clone());
    let report = ui.post.clone();
    std::thread::spawn(move || {
        let mut loudest = 0;
        let send = |pcm: Vec<u8>| {
            loudest = loudest.max(app::peak(&pcm));
            let _ = sink.send(ToWorker::Audio(pcm));
        };
        match record(flag, || report(ToUi::MicOn), send) {
            Err(e) => report(ToUi::Halted(format!("{e}. Check Settings > Privacy > Microphone."))),
            Ok(()) if (1..app::FAINT).contains(&loudest) => report(ToUi::Note(app::FAINT_MIC.into())),
            Ok(()) => {}
        }
    });
    ui.talking = Some(stop);
    ui.pill.listen(click);
    set_text(
        ui.main,
        ID_STATUS,
        if click {
            "Listening: press Talk again when you are done"
        } else {
            "Listening: let go of the talk keys when you are done"
        },
    );
    if !click {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(Some(ui.main), TIMER_TALK, 30, None) };
    }
    show_pill(ui);
}

/// The Live button: start Live voice, once they agree to what it sends and
/// costs, or end it.
fn live_clicked(ui: &mut Ui) {
    if ui.pill.live().is_some() {
        live_ended(ui, None); // the microphone stops now, whatever the brain does
        let _ = ui.worker.send(ToWorker::Live(None));
        return;
    }
    // The recorder, or the tail after the keys, still holds its flag: Live
    // would hear the end of a sentence that is already on its way.
    if ui.talking.is_some() || ui.ending.as_ref().is_some_and(|f| Arc::strong_count(f) > 1) {
        return append_history(ui.main, app::STILL_TALKING);
    }
    if ui.voice_waits {
        voice_ready(ui);
    }
    if ui.voice_stdin.is_some() {
        return append_history(ui.main, "The voice for this PC is still downloading.");
    }
    let key = read_key("OPENAI_API_KEY").is_some();
    if !ui.settings.local_voice && !(ui.settings.voice_asked && key) {
        match message_box(ui.main, app::VOICE_OFFER, MB_YESNOCANCEL | MB_ICONQUESTION) {
            IDYES => return get_voice(ui),
            IDNO => {
                ui.settings.voice_asked = true;
                save_settings(&ui.settings);
            }
            _ => return,
        }
    }
    let local = ui.settings.local_voice;
    if !local && !key {
        return append_history(
            ui.main,
            "Live voice needs an OpenAI API key: a ChatGPT plan has no voice. Add the key in Settings.",
        );
    }
    // The limit is there for what OpenAI bills.
    let left = if local {
        Duration::from_secs(24 * 3600)
    } else {
        ui.settings.live_left(&today())
    };
    if left < Duration::from_secs(10) {
        return append_history(ui.main, app::LIVE_DAY_OVER);
    }
    note_front(ui);
    if local && !disclosed(ui) {
        return;
    }
    let consent = if local { app::LOCAL_CONSENT } else { app::LIVE_CONSENT };
    if !(local && ui.settings.voice_told) && message_box(ui.main, consent, MB_OKCANCEL | MB_ICONINFORMATION) != IDOK {
        return;
    }
    if local && !ui.settings.voice_told {
        ui.settings.voice_told = true;
        save_settings(&ui.settings);
    }
    if ui.settings.mode != Mode::Drive || !ui.settings.private.is_empty() {
        append_history(ui.main, app::LIVE_CANNOT_OPEN);
    }
    let _ = ui.voice.send(None);
    ui.pill.set_live(true);
    *live_line(&ui.live_line) = None; // of the last Live: its sound must not go there
    live_listen(ui);
    if ui.settings.mode == Mode::Drive {
        // SAFETY: our own window; out of the way, as when a task starts.
        unsafe {
            let _ = ShowWindow(ui.main, SW_HIDE);
        }
    }
    show_pill(ui);
    let _ = ui.worker.send(ToWorker::Target(ui.front));
    if ui.worker.send(ToWorker::Live(Some(left))).is_err() {
        live_ended(ui, Some(NO_WORKER.into()));
    }
}

/// The model listens now.
fn live_began(ui: &mut Ui) {
    if ui.pill.live().is_none() {
        // Ended before it was ready: it must not run unseen.
        let _ = ui.worker.send(ToWorker::Live(None));
        return;
    }
    if !ui.settings.local_voice {
        ui.live_since.get_or_insert_with(Instant::now);
    }
}

/// Get the voice for this PC, in the background: ToUi::Voice says how far it is.
fn get_voice(ui: &mut Ui) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if ui.voice_stdin.is_some() || ui.voice_waits {
        return;
    }
    let Some(python) = std::env::current_exe().ok().and_then(|exe| brain::bundled_python(&exe)) else {
        return append_history(ui.main, "The voice for this PC needs the installed Freefall.");
    };
    let child = brain::speech_install_command(&python, app::LOCAL_SPEECH)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            return append_history(ui.main, &format!("The voice for this PC cannot be downloaded: {e}"));
        }
    };
    ui.voice_stdin = child.stdin.take();
    ui.voice_run += 1;
    let run = ui.voice_run;
    append_history(
        ui.main,
        "Downloading the voice for this PC (670 MB). You can go on meanwhile.",
    );
    let post = ui.post.clone();
    std::thread::spawn(move || {
        use std::io::BufRead;
        let mut end = Err("The voice for this PC was not downloaded. Try again.".to_string());
        for line in std::io::BufReader::new(child.stdout.take().expect("piped"))
            .lines()
            .map_while(Result::ok)
        {
            match app::voice_news(&line) {
                Some(Ok(p)) if p < 100 => post(ToUi::Voice(run, Ok(p))),
                Some(done) => end = done,
                None => {}
            }
        }
        let _ = child.wait();
        post(ToUi::Voice(run, end));
    });
}

fn on_voice(ui: &mut Ui, run: u32, news: Result<u8, String>) {
    if ui.voice_stdin.is_none() || run != ui.voice_run {
        return; // cancelled
    }
    match news {
        Ok(p) if p < 100 => return set_text(ui.main, ID_STATUS, &format!("Downloading the voice: {p} %")),
        Ok(_) => voice_ready(ui),
        Err(e) => append_history(ui.main, &e),
    }
    ui.voice_stdin = None;
    set_text(ui.main, ID_STATUS, "Ready");
}

/// Use the voice for this PC from now on, or once nothing runs: a new voice
/// ends the running task.
fn voice_ready(ui: &mut Ui) {
    ui.voice_waits = ui.pill.busy() || ui.pill.live().is_some() || ui.talking.is_some();
    if ui.voice_waits {
        return;
    }
    ui.settings.local_voice = true;
    save_settings(&ui.settings);
    let _ = ui.worker.send(ToWorker::Reconfigure(Box::new(ui.settings.clone())));
    append_history(ui.main, "The voice for this PC is ready: press Live and speak.");
}

/// Open the microphone of Live, from the click that starts it: what is said
/// before the model listens waits here, and is dropped if Live never starts.
fn live_listen(ui: &mut Ui) {
    if ui.live_mic.is_some() || ui.pill.muted() {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (flag, sink, report) = (stop.clone(), ui.worker.clone(), ui.post.clone());
    let (last, line) = (ui.live_recorder.take(), ui.live_line.clone());
    let local = ui.settings.local_voice;
    ui.live_recorder = Some(std::thread::spawn(move || {
        if let Some(last) = last {
            let _ = last.join();
        }
        // Open again for the brain, before the first sound. No news when it was.
        // As below, the lock is free again before it waits for the brain.
        let open = live_line(&line).clone();
        let _ = open.map(|l| l.mute(false));
        let mut sound = app::Sound::default();
        let mut early = app::Early::default();
        let send = |mut pcm: Vec<u8>| {
            if local && SPEAKING.load(Ordering::Relaxed) {
                pcm.fill(0); // else Freefall would answer its own voice
            }
            early.push(&pcm);
            // On its own line of code: the lock is free again before the send.
            let line = live_line(&line).clone();
            let Some(line) = line else { return };
            for pcm in early.take() {
                // Refused once muted or ended. A line that fails went with its
                // session, which the worker tells the window.
                if line.send(&pcm, &flag).is_ok() {
                    sound.sent(&pcm).iter().for_each(|l| journal::note("voice", l));
                }
            }
        };
        let recorded = record(flag.clone(), || report(ToUi::MicOn), send);
        sound.end().iter().for_each(|l| journal::note("voice", l));
        // Once muted or ended, its failure is no news for what runs now.
        if let Err(e) = recorded
            && !flag.load(Ordering::Relaxed)
        {
            let why = format!("{e}. Check Settings > Privacy > Microphone.");
            report(ToUi::Live(app::Live::Off(Some(why))));
            let _ = sink.send(ToWorker::Live(None));
        }
    }));
    ui.live_mic = Some(stop);
}

/// Close the microphone of Live voice, or open it again. While Live still
/// connects this only decides how it starts.
fn mute_clicked(ui: &mut Ui) {
    let off = !ui.pill.muted();
    let recording = if off { ui.live_mic.take() } else { None };
    if let Some(stop) = &recording {
        stop.store(true, Ordering::SeqCst);
    }
    // Read once nothing more can leave. Without a recording or a line, nothing
    // was sent: closed at once.
    let line = live_line(&ui.live_line).clone();
    ui.pill.mute(off, recording.is_some() && line.is_some());
    if recording.is_some() {
        // Behind the last sound, in the order of the clicks, and on a thread:
        // this one never waits for the brain.
        let last = ui.live_recorder.take();
        ui.live_recorder = Some(std::thread::spawn(move || {
            if let Some(last) = last {
                let _ = last.join();
            }
            let _ = line.map(|l| l.mute(true)); // a line that fails went with its session
        }));
    } else if !off {
        live_listen(ui);
    }
    show_pill(ui);
}

/// The date here, for the daily limit of Live voice.
fn today() -> String {
    // SAFETY: a plain read.
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

/// Count the seconds of Live voice since the last count, on the day they end.
/// Done with each reply too, so that a crash loses little.
fn live_count(ui: &mut Ui) {
    let Some(since) = ui.live_since.as_mut() else { return };
    let time = Duration::from_secs(since.elapsed().as_secs());
    *since += time;
    ui.settings.live_ran(today(), time);
    save_settings(&ui.settings);
}

fn live_ended(ui: &mut Ui, why: Option<String>) {
    if let Some(stop) = ui.live_mic.take() {
        stop.store(true, Ordering::Relaxed);
    }
    live_count(ui);
    ui.live_since = None;
    ui.allowed.clear();
    let Some(usd) = ui.pill.live() else { return };
    answer_confirm(ui, false); // what it was about to do ends with it
    ui.pill.set_live(false);
    if let Some(why) = why {
        append_history(ui.main, &why);
    }
    if ui.settings.local_voice {
        return append_history(ui.main, "Live voice is off.");
    }
    append_history(
        ui.main,
        &format!("Live voice is off. It cost about ${usd:.2}, without the model of your tasks."),
    );
}

/// Take the chosen talk keys, or the next ones no other program has.
fn take_talk_keys(main: HWND, chosen: &str) -> Option<usize> {
    app::talk_order(chosen).into_iter().find(|&i| {
        let (_, shift, vk) = app::TALK_KEYS[i];
        let with = MOD_CONTROL | MOD_NOREPEAT | if shift { MOD_SHIFT } else { Default::default() };
        // SAFETY: a hot key for our own window; the one it had is given back first.
        unsafe {
            let _ = UnregisterHotKey(Some(main), HOTKEY_TALK);
            RegisterHotKey(Some(main), HOTKEY_TALK, with, vk).is_ok()
        }
    })
}

/// The keys that work, by name.
fn talk_name(keys: Option<usize>) -> &'static str {
    keys.map_or(app::NO_TALK_KEYS, |i| app::TALK_KEYS[i].0)
}

/// Said when the keys that work are not the chosen ones.
fn talk_taken(chosen: &str, keys: Option<usize>) -> Option<String> {
    let name = talk_name(keys);
    (name != chosen).then(|| format!("{chosen} is used by another program. To talk, hold {name}."))
}

fn talk_poll(ui: &mut Ui) {
    let vk = ui.talk_keys.map_or(0, |i| app::TALK_KEYS[i].2);
    // SAFETY: plain key state reads.
    let held = unsafe { GetAsyncKeyState(vk as i32) < 0 && GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 };
    if !held {
        talk_end(ui);
    }
}

/// Stop recording at once; what was said is not sent.
fn stop_recording(ui: &mut Ui) {
    // SAFETY: our own timer.
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_TALK);
    }
    for stop in [ui.talking.take(), ui.ending.take()].into_iter().flatten() {
        stop.store(true, Ordering::Relaxed);
    }
}

/// People let go of the keys while they finish the last word.
const TAIL: Duration = Duration::from_millis(300);

fn talk_end(ui: &mut Ui) {
    let Some(stop) = ui.talking.take() else { return };
    // SAFETY: our own timer.
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_TALK);
    }
    ui.ending = Some(stop.clone());
    let mut p = POINT::default();
    // SAFETY: valid out pointer.
    let pointer = unsafe { GetCursorPos(&mut p) }.ok().map(|_| [p.x as f64, p.y as f64]);
    journal::note("person", "let go of the talk keys");
    begin(ui, "", "Transcribing");
    let (worker, report) = (ui.worker.clone(), ui.post.clone());
    std::thread::spawn(move || {
        std::thread::sleep(TAIL);
        if stop.swap(true, Ordering::Relaxed) {
            return; // stopped meanwhile (Esc twice)
        }
        // Let the recorder hand over its last chunk first.
        std::thread::sleep(Duration::from_millis(60));
        if worker.send(ToWorker::AudioEnd(pointer)).is_err() {
            report(ToUi::Halted(NO_WORKER.into()));
        }
    });
}

const NO_WORKER: &str = "Freefall cannot run anything: restart it (Quit is in the icon's menu).";

/// Hold the running task. A question on screen is withdrawn: the brain asks
/// again if it still matters.
fn hold(ui: &mut Ui) {
    answer(ui, None);
    let _ = ui.worker.send(ToWorker::Pause);
}

/// The pill's Correct button: hold the task and type what to change.
fn correct(ui: &mut Ui) {
    hold(ui);
    ui.pill.on(&ToUi::Held(Some(false)));
    show_pill(ui);
    focus_field(ui.pill_window);
}

/// The pill never takes the keyboard by itself, so its field asks for it.
fn focus_field(pill: HWND) {
    // SAFETY: our own window and control.
    unsafe {
        let _ = SetForegroundWindow(pill);
        let _ = SetFocus(Some(item(pill, ID_PILL_FIELD)));
    }
}

/// Resume, or Enter in the pill's field: go on, with the correction if one is typed.
fn resume(ui: &mut Ui) {
    let text = get_text(ui.pill_window, ID_PILL_FIELD).trim().to_string();
    give_back(ui);
    if text.is_empty() {
        let _ = ui.worker.send(ToWorker::Resume);
    } else {
        ask(ui, text);
    }
}

/// The keyboard goes from the pill back to the app the task works in.
fn give_back(ui: &Ui) {
    // SAFETY: plain calls; a window that is gone is refused.
    unsafe {
        if GetForegroundWindow() == ui.pill_window
            && let Some(front) = ui.front
        {
            let _ = SetForegroundWindow(HWND(front as *mut _));
        }
    }
}

// --------------------------------------------------------------- saved tasks

/// Ask for a name for the last task, in the pill; or say why it cannot be saved.
fn name_task(ui: &mut Ui) {
    let Some(request) = &ui.last_task else { return };
    if let Some(why) = saved::blocked(&ui.saved, request) {
        append_history(ui.main, why);
        ui.last_task = None;
        ui.pill.fail(why);
        show_pill(ui);
        return;
    }
    set_field(ui.pill_window, ID_PILL_FIELD, "");
    ui.pill.name("");
    show_pill(ui);
    focus_field(ui.pill_window);
}

/// Save in the pill, or Enter in its field.
fn keep_task(ui: &mut Ui) {
    let Some(request) = &ui.last_task else { return };
    let mut tasks = ui.saved.clone();
    match saved::add(&mut tasks, &get_text(ui.pill_window, ID_PILL_FIELD), request) {
        Err(why) => ui.pill.name(why),
        Ok(name) => {
            if let Err(e) = write_whole(tasks_path(), &saved::format(&tasks)) {
                ui.pill.name(&format!("The task cannot be saved: {e}"));
            } else {
                (ui.saved, ui.last_task) = (tasks, None);
                let said = format!("Saved. To run it, say or type: run {name}");
                append_history(ui.main, &said);
                ui.pill.say(&said);
                give_back(ui);
            }
        }
    }
    show_pill(ui);
}

/// The Tasks button: run or delete a saved task, or save the last one.
fn tasks_clicked(ui: &mut Ui) {
    const SAVE: usize = 1;
    const FIRST: usize = 10;
    let grayed = |off: bool| if off { MF_STRING | MF_GRAYED } else { MF_STRING };
    let busy = ui.pill.busy() || ui.talking.is_some();
    // SAFETY: popup menus of ours, destroyed with the first after use, over our own button.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        if ui.saved.is_empty() {
            let _ = AppendMenuW(menu, grayed(true), 0, &wide(&tr("No saved task yet")));
        }
        for (i, (name, _)) in ui.saved.iter().enumerate() {
            let Ok(sub) = CreatePopupMenu() else { continue };
            let _ = AppendMenuW(sub, grayed(busy), FIRST + 2 * i, &wide(&tr("Run")));
            let _ = AppendMenuW(sub, MF_STRING, FIRST + 2 * i + 1, &wide(&tr("Delete")));
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, &wide(&name.replace('&', "&&")));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let none = busy || ui.last_task.is_none();
        let _ = AppendMenuW(menu, grayed(none), SAVE, &wide(&tr("Save the last task...")));
        let mut r = RECT::default();
        let _ = GetWindowRect(item(ui.main, ID_TASKS), &mut r);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN;
        let chosen = TrackPopupMenu(menu, flags, r.left, r.top, Some(0), ui.main, None).0 as usize;
        let _ = DestroyMenu(menu);
        chosen
    };
    match chosen {
        SAVE => name_task(ui),
        FIRST.. => {
            let i = (chosen - FIRST) / 2;
            let Some((name, request)) = ui.saved.get(i).cloned() else {
                return;
            };
            if (chosen - FIRST) % 2 == 0 {
                if disclosed(ui) {
                    ask(ui, request);
                }
                return;
            }
            let sure = format!("Delete the saved task \"{name}\"?");
            if message_box(ui.main, &sure, MB_YESNO | MB_ICONQUESTION) != IDYES {
                return;
            }
            let mut tasks = ui.saved.clone();
            tasks.remove(i);
            match write_whole(tasks_path(), &saved::format(&tasks)) {
                Ok(()) => ui.saved = tasks,
                Err(e) => append_history(ui.main, &format!("The task cannot be deleted: {e}")),
            }
        }
        _ => {}
    }
}

// -------------------------------------------------------------------- updates

/// The newer version the button offers, if any.
fn update_known(ui: &Ui) -> Option<&str> {
    let (s, mine) = (&ui.settings, update::installed(crate::BUILD)?);
    update::newer(&s.update_to, mine).then_some(&s.update_to)
}

/// Once a day too for an app that stays open; tried again each hour until
/// GitHub answers.
fn update_daily(ui: &mut Ui) {
    if ui.settings.update_check && ui.settings.update_day != today() {
        run_update(ui, false);
    }
}

const LOOKING: &str = "Checking…";

/// The settings' button: look for an update now, and say what came of it.
fn look_clicked(ui: &mut Ui) {
    if ui.update.is_some() || update_known(ui).is_some() {
        return update_clicked(ui);
    }
    run_update(ui, false);
    // Also while a look of its own is under way: its answer is this one's.
    ui.look = if ui.updating.is_some() {
        LOOKING
    } else {
        "Not installed"
    };
    refresh_home(ui);
}

/// Run `freefall update` on its own thread; ToUi::Update has the result.
fn run_update(ui: &mut Ui, download: bool) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if ui.updating.is_some() {
        return;
    }
    let python = std::env::current_exe().ok().and_then(|exe| brain::bundled_python(&exe));
    let (Some(python), Some(version)) = (python, update::installed(crate::BUILD)) else {
        return; // not the installed app
    };
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Freefall").join("updates")) else {
        return;
    };
    let mut cmd = brain::update_command(&python, version, download.then_some(dir.as_path()));
    cmd.creation_flags(CREATE_NO_WINDOW);
    ui.updating = Some(download);
    refresh_home(ui);
    let post = ui.post.clone();
    std::thread::spawn(move || {
        let out = cmd.output().map_err(|e| e.to_string());
        post(ToUi::Update(
            out.and_then(|o| update::answer(&String::from_utf8_lossy(&o.stdout))),
        ));
    });
}

fn on_update(ui: &mut Ui, result: Result<Option<Update>, String>) {
    let download = ui.updating.take() == Some(true);
    let asked = std::mem::replace(&mut ui.look, "Check now") == LOOKING;
    match &result {
        Err(_) if asked => ui.look = "No answer",
        Ok(None) if asked => ui.look = "Up to date",
        _ => {}
    }
    match result {
        // The daily check says nothing when it fails: it is tried again.
        Err(e) if download || asked => append_history(ui.main, &format!("Error: Update: {e}")),
        Err(_) => {}
        Ok(found) => {
            let version = found.as_ref().map(|u| u.version.clone()).unwrap_or_default();
            if !version.is_empty() && version != ui.settings.update_to {
                append_history(
                    ui.main,
                    &format!("Freefall {version} is available: press Update to install it."),
                );
            }
            (ui.settings.update_day, ui.settings.update_to) = (today(), version);
            save_settings(&ui.settings);
            if download {
                ui.update = found.filter(|u| u.file.is_some());
                install_update(ui);
            }
        }
    }
    refresh_home(ui);
}

/// The Update button: nothing is downloaded or installed without this click.
fn update_clicked(ui: &mut Ui) {
    if ui.update.is_some() {
        return install_update(ui);
    }
    let Some(version) = update_known(ui) else { return };
    let text = format!(
        "Install Freefall {version}?\n\nFreefall downloads it from GitHub, checks its signature and closes. Windows then asks for your permission and shows an unknown publisher: this app has no paid certificate.\n\nWhen it is installed, start Freefall again from the Start menu."
    );
    if message_box(ui.main, &text, MB_OKCANCEL | MB_ICONINFORMATION) == IDOK {
        run_update(ui, true);
    }
}

/// Quit, then start the installer that was downloaded (the end of `run_inner`):
/// it replaces files this app and the brain use.
fn install_update(ui: &mut Ui) {
    if ui.pill.busy() || ui.pill.live().is_some() || ui.talking.is_some() {
        return append_history(
            ui.main,
            "The update is ready: press Update again when Freefall is idle.",
        );
    }
    ui.install = true;
    // SAFETY: our own window: as Quit in the icon's menu.
    unsafe {
        let _ = PostMessageW(Some(ui.main), WM_DESTROY, WPARAM(0), LPARAM(0));
    }
}

/// The way to the worker. What the person asks is logged here, when they ask
/// it: the worker can be busy.
#[derive(Clone)]
struct ToWorkerThread(Sender<ToWorker>);

impl ToWorkerThread {
    fn send(&self, m: ToWorker) -> Result<(), mpsc::SendError<ToWorker>> {
        if let Some(what) = app::asked(&m) {
            journal::note("person", &what);
        }
        self.0.send(m)
    }
}

/// Send a task, or a correction of the running one.
fn ask(ui: &mut Ui, text: String) {
    append_said(ui.main, &format!("> {text}"));
    draw_ink(ui, app::Ink::Clear);
    begin(ui, &text, "Starting");
    let _ = ui.worker.send(ToWorker::Target(ui.front));
    if ui.worker.send(ToWorker::Task(text)).is_err() {
        on_worker(ui, ToUi::Halted(NO_WORKER.into()));
    }
}

/// A task starts, or goes on corrected. In Drive the window gets out of the
/// way: it is on top, the model does not see it, and a click meant for the app
/// under it would land on it. The pill takes over.
fn begin(ui: &mut Ui, task: &str, step: &str) {
    ui.allowed.clear();
    set_field(ui.pill_window, ID_PILL_FIELD, "");
    ui.pill.work(task, step);
    set_text(ui.main, ID_STATUS, step);
    if ui.settings.mode == Mode::Drive {
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(ui.main, SW_HIDE);
        }
    }
    show_pill(ui);
    // SAFETY: our own window, painted now; plain reads: the time, and when
    // Windows got the click or key handled here.
    let took = unsafe {
        let _ = RedrawWindow(Some(ui.pill_window), None, None, RDW_UPDATENOW | RDW_ALLCHILDREN);
        GetTickCount().wrapping_sub(GetMessageTime() as u32)
    };
    journal::note("app", &format!("shown in {took} ms"));
}

// ------------------------------------------------------------------- windows

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// Sizes a top-level window so its client area is `w`x`h` at 96 DPI, scaled
/// to its monitor (the title bar grows with the scale too).
fn fit(h: HWND, w: i32, hh: i32) {
    // SAFETY: plain queries and a resize of our own window.
    unsafe {
        let dpi = GetDpiForWindow(h);
        let style = WINDOW_STYLE(GetWindowLongW(h, GWL_STYLE) as u32);
        let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
        let mut r = RECT {
            left: 0,
            top: 0,
            right: scale(w, dpi),
            bottom: scale(hh, dpi),
        };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi);
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// A child control; `r` is in pixels at 96 DPI and scaled to the parent's monitor.
fn control(parent: HWND, class: PCWSTR, text: &str, style: u32, ex: WINDOW_EX_STYLE, r: [i32; 4], id: i32) -> HWND {
    // SAFETY: a plain query on our own window.
    let dpi = unsafe { GetDpiForWindow(parent) };
    // SAFETY: a child window of our own top-level window.
    let h = unsafe {
        CreateWindowExW(
            ex,
            class,
            &wide(&tr(text)),
            WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
            scale(r[0], dpi),
            scale(r[1], dpi),
            scale(r[2], dpi),
            scale(r[3], dpi),
            Some(parent),
            Some(HMENU(id as usize as *mut _)),
            None,
            None,
        )
    }
    .unwrap_or_default();
    let font = font(Font::Body, dpi);
    // SAFETY: a control of ours; the font is never deleted.
    unsafe { SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))) };
    PLACES.with(|p| p.borrow_mut().push((h, r)));
    h
}

thread_local! {
    /// Each control, and where it was made, at 96 DPI.
    static PLACES: RefCell<Vec<(HWND, [i32; 4])>> = const { RefCell::new(Vec::new()) };
}

/// The scale of the monitor `h` is on. For the pill and the pointer: Windows
/// can leave `GetDpiForWindow` at the old scale for windows never activated.
fn screen_dpi(h: HWND) -> u32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: plain queries.
    let _ = unsafe {
        GetDpiForMonitor(
            MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST),
            MDT_EFFECTIVE_DPI,
            &mut x,
            &mut y,
        )
    };
    x
}

/// The controls of `parent` at its monitor's scale, after that changed. The
/// pill's are only given their font: `show_pill` places them.
fn rescale(parent: HWND, dpi: u32) {
    let font = font(Font::Body, dpi);
    let places = PLACES.with(|p| p.borrow().clone());
    for (h, r) in places {
        // SAFETY: controls of our own windows, which live as long as the app; the font is never deleted.
        unsafe {
            if !IsChild(parent, h).as_bool() {
                continue;
            }
            // It follows the scale by itself; a new font would undo its colours.
            if GetDlgCtrlID(h) != ID_HISTORY {
                SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            }
            if r != [0; 4] {
                let [x, y, w, hh] = r.map(|v| scale(v, dpi));
                let _ = SetWindowPos(h, None, x, y, w, hh, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
}

fn item(parent: HWND, id: i32) -> HWND {
    // SAFETY: a child of our own window, or null.
    unsafe { GetDlgItem(Some(parent), id) }.unwrap_or_default()
}

/// Text of the app's own, in the person's language.
fn set_text(parent: HWND, id: i32, text: &str) {
    set_field(parent, id, &tr(text));
}

/// A field's content, as it is.
fn set_field(parent: HWND, id: i32, text: &str) {
    if get_text(parent, id) == text {
        return; // set again, it would only blink
    }
    // SAFETY: a child of our own window.
    unsafe {
        let _ = SetWindowTextW(item(parent, id), &wide(text));
    }
}

fn get_text(parent: HWND, id: i32) -> String {
    let h = item(parent, id);
    // SAFETY: the buffer holds len + 1 u16s.
    unsafe {
        let len = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

/// A line of the app's own, in the person's language.
fn append_history(main: HWND, line: &str) {
    append_line(main, line, &tr(line));
}

/// What the person or the model said, as it is.
fn append_said(main: HWND, text: &str) {
    append_line(main, text, text);
}

/// `line`, in English, gives the colour; `shown` is what it says.
fn append_line(main: HWND, line: &str, shown: &str) {
    let h = item(main, ID_HISTORY);
    // SAFETY: a rich edit control of ours; the format and the text outlive the calls.
    unsafe {
        let len = GetWindowTextLengthW(h);
        SendMessageW(h, EM_SETSEL, Some(WPARAM(len as usize)), Some(LPARAM(len as isize)));
        let (color, bold) = match app::tone(line) {
            app::Tone::Ask => (look::ACCENT, true),
            app::Tone::Good => (look::GOOD, false),
            app::Tone::Bad => (look::DANGER, false),
            app::Tone::Plain => (look::TEXT, false),
        };
        let mut format = CHARFORMATW {
            cbSize: size_of::<CHARFORMATW>() as u32,
            dwMask: CFM_COLOR | CFM_BOLD,
            crTextColor: color,
            ..Default::default()
        };
        if bold {
            format.dwEffects = CFE_BOLD;
        }
        SendMessageW(
            h,
            EM_SETCHARFORMAT,
            Some(WPARAM(SCF_SELECTION as usize)),
            Some(LPARAM(&format as *const _ as isize)),
        );
        let text = wide(&format!("{shown}\r\n"));
        SendMessageW(h, EM_REPLACESEL, Some(WPARAM(0)), Some(LPARAM(text.as_ptr() as isize)));
        SendMessageW(h, WM_VSCROLL, Some(WPARAM(SB_BOTTOM.0 as usize)), None);
    }
}

/// Static control styles: an & is an &, and a cut line ends in "...".
const SS_NOPREFIX: u32 = 0x80;
const SS_ENDELLIPSIS: u32 = 0x4000;

/// The boxes drawn behind the controls of each page, `[x, y, w, h]` at 96 DPI.
const HOME_CARDS: [[i32; 4]; 2] = [[14, 78, 372, 396], [14, 486, 228, 34]];
const SETTINGS_CARDS: [[i32; 4]; 3] = [[14, 50, 372, 150], [14, 208, 372, 132], [14, 348, 372, 254]];
const FIELDS: [[i32; 4]; 3] = [[26, 142, 348, 30], [26, 234, 348, 30], [26, 502, 348, 72]];
const MODE_TRAY: [i32; 4] = [14, 10, 372, 36];
const MAIN_SIZE: [i32; 2] = [400, 612];

/// The controls of the two pages; the settings page starts hidden.
fn build_main(h: HWND, talk_keys: &str) -> [Vec<HWND>; 2] {
    let label = |text: &str, r, id| {
        control(
            h,
            w!("STATIC"),
            text,
            SS_NOPREFIX | SS_ENDELLIPSIS,
            Default::default(),
            r,
            id,
        )
    };
    let edit = |style: i32, r, id| {
        let style = (ES_AUTOHSCROLL | ES_LEFT | style) as u32 | WS_TABSTOP.0;
        control(h, w!("EDIT"), "", style, Default::default(), r, id)
    };
    let button = |text: &str, style: i32, r, id| {
        control(
            h,
            w!("BUTTON"),
            text,
            style as u32 | WS_TABSTOP.0,
            Default::default(),
            r,
            id,
        )
    };
    let mut home = Vec::new();
    for (i, m) in MODES.into_iter().enumerate() {
        let i = i as i32;
        home.push(button(
            app::mode_name(m).0,
            BS_OWNERDRAW,
            [16 + 92 * i, 12, 92, 32],
            ID_MODES + i,
        ));
    }
    home.push(label("", [14, 54, 372, 18], ID_HINT));
    // SAFETY: a system library that registers the rich edit class; kept loaded.
    let rich = unsafe { LoadLibraryW(w!("Msftedit.dll")) }.is_ok();
    let history = control(
        h,
        if rich { w!("RICHEDIT50W") } else { w!("EDIT") },
        "",
        (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0 | WS_TABSTOP.0,
        Default::default(),
        [22, 86, 358, 380],
        ID_HISTORY,
    );
    home.push(history);
    // Read before the field by a screen reader; the field shows its own cue.
    home.push(label("Ask Freefall", [14, 474, 0, 0], 0));
    let ask = edit(0, [24, 494, 208, 20], ID_ASK);
    home.push(ask);
    home.push(button("Talk", BS_OWNERDRAW, [250, 486, 64, 34], ID_TALK));
    home.push(button("Send", BS_OWNERDRAW, [322, 486, 64, 34], ID_SEND));
    home.push(button("Stop", BS_OWNERDRAW, [322, 486, 64, 34], ID_STOP));
    home.push(label("", [14, 528, 372, 18], ID_STATUS));
    home.push(label("", [14, 548, 372, 18], ID_FOOT));
    home.push(button("Tasks", BS_OWNERDRAW, [14, 574, 90, 28], ID_TASKS));
    home.push(button("Update", BS_OWNERDRAW, [112, 574, 106, 28], ID_UPDATE));
    home.push(button("Live", BS_OWNERDRAW, [226, 574, 72, 28], ID_LIVE));
    home.push(button("Settings", BS_OWNERDRAW, [306, 574, 80, 28], ID_SETTINGS));

    let mut page = vec![
        button("Back", BS_OWNERDRAW, [14, 12, 64, 28], ID_BACK),
        label("Settings", [90, 18, 60, 18], 0),
        button("Continue with ChatGPT", BS_OWNERDRAW, [152, 12, 146, 28], ID_PLAN),
        button("Save", BS_OWNERDRAW, [306, 12, 80, 28], ID_SAVE),
        label("Model", [26, 56, 348, 18], 0),
    ];
    // An editable list: the usual models, and any other typed in.
    let models = control(
        h,
        w!("COMBOBOX"),
        "",
        (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32 | WS_TABSTOP.0 | WS_VSCROLL.0,
        Default::default(),
        [26, 74, 348, 200],
        ID_MODEL,
    );
    page.push(models);
    page.extend([
        label(
            "Pick one, type any vendor:model, or use your ChatGPT plan.",
            [26, 102, 348, 18],
            ID_HINT,
        ),
        label("", [26, 122, 348, 18], ID_KEY_STATE),
        edit(ES_PASSWORD, [36, 149, 328, 18], ID_KEY),
        label(
            "Kept in Windows Credential Manager, given only to the brain.",
            [26, 176, 348, 18],
            ID_HINT,
        ),
        label("Private mode: share and read only this app", [26, 214, 348, 18], 0),
        edit(0, [36, 241, 328, 18], ID_PRIVATE),
        label(
            "For example notepad. Empty: Freefall sees the whole screen.",
            [26, 267, 348, 18],
            ID_HINT,
        ),
        button(
            "Allow Drive mode (real mouse and keyboard)",
            BS_AUTOCHECKBOX,
            [26, 288, 348, 22],
            ID_DRIVE,
        ),
        button(
            "Speak replies (Windows voice, on this computer)",
            BS_AUTOCHECKBOX,
            [26, 312, 348, 22],
            ID_SPEAK,
        ),
    ]);
    let list = |r, id| {
        let style = CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0;
        control(h, w!("COMBOBOX"), "", style, Default::default(), r, id)
    };
    page.push(label("You speak", [26, 354, 108, 18], 0));
    let languages = list([26, 372, 108, 200], ID_LANGUAGE);
    page.push(languages);
    page.push(label("Pointer in Drive", [146, 354, 108, 18], 0));
    let speeds = list([146, 372, 108, 200], ID_POINTER);
    page.push(speeds);
    page.push(label("Live, per day", [266, 354, 108, 18], 0));
    let minutes = list([266, 372, 108, 200], ID_LIVE_MINUTES);
    page.push(minutes);
    page.push(label("Keys to hold to talk", [26, 408, 160, 18], 0));
    let keys = list([194, 404, 180, 200], ID_TALK_KEYS);
    page.push(keys);
    page.push(button(
        "Updates at each start (GitHub)",
        BS_AUTOCHECKBOX,
        [26, 432, 236, 22],
        ID_UPDATE_CHECK,
    ));
    page.push(button("Check now", BS_OWNERDRAW, [270, 431, 104, 24], ID_LOOK));
    page.push(button(
        "Voice on this PC, free (off: OpenAI)",
        BS_AUTOCHECKBOX,
        [26, 454, 236, 22],
        ID_LOCAL_VOICE,
    ));
    page.push(label("Your instructions, for every task", [26, 482, 240, 18], 0));
    page.push(button("Copy the log", BS_OWNERDRAW, [270, 474, 104, 24], ID_LOG));
    let instructions = control(
        h,
        w!("EDIT"),
        "",
        (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VSCROLL.0 | WS_TABSTOP.0,
        Default::default(),
        [34, 508, 332, 60],
        ID_INSTRUCTIONS,
    );
    page.push(instructions);
    page.push(label(
        "Sent to the model's company. Freefall still asks before it acts.",
        [26, 578, 348, 18],
        ID_HINT,
    ));
    let add = |list: HWND, name: &str| {
        // SAFETY: a list of ours; the string is copied.
        unsafe {
            SendMessageW(
                list,
                CB_ADDSTRING,
                None,
                Some(LPARAM(wide(&tr(name)).as_ptr() as isize)),
            )
        };
    };
    app::LANGUAGES.iter().for_each(|l| add(languages, l.1));
    app::POINTER_SPEEDS.iter().for_each(|p| add(speeds, p.1));
    app::LIVE_MINUTES.iter().for_each(|m| add(minutes, m.1));
    app::TALK_KEYS.iter().for_each(|k| add(keys, k.0));
    app::MODELS.iter().for_each(|m| add(models, m));
    // SAFETY: controls of ours; the strings are copied.
    unsafe {
        SendMessageW(instructions, EM_LIMITTEXT, Some(WPARAM(app::MAX_INSTRUCTIONS)), None);
        SendMessageW(history, EM_EXLIMITTEXT, None, Some(LPARAM(1 << 24)));
        SendMessageW(
            ask,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(wide(&tr("Ask Freefall")).as_ptr() as isize)),
        );
        for c in &page {
            let _ = ShowWindow(*c, SW_HIDE);
        }
    }
    append_history(
        h,
        &format!("Ask below, or hold {talk_keys} to talk. Esc twice stops everything."),
    );
    [home, page]
}

/// True while the settings page shows (kept in the window for its paint).
fn on_settings(main: HWND) -> bool {
    // SAFETY: a plain read of our own window.
    unsafe { GetWindowLongPtrW(main, GWLP_USERDATA) != 0 }
}

/// Show the home or the settings page; the settings start from what is saved.
fn show_page(ui: &mut Ui, settings: bool) {
    if settings {
        let s = &ui.settings;
        set_field(ui.main, ID_MODEL, &s.model);
        set_field(ui.main, ID_KEY, "");
        set_field(ui.main, ID_PRIVATE, &s.private);
        for (id, on) in [
            (ID_DRIVE, s.drive_allowed),
            (ID_SPEAK, s.speak),
            (ID_UPDATE_CHECK, s.update_check),
            (
                ID_LOCAL_VOICE,
                s.local_voice || ui.voice_stdin.is_some() || ui.voice_waits,
            ),
        ] {
            // SAFETY: a check box of ours.
            unsafe { SendMessageW(item(ui.main, id), BM_SETCHECK, Some(WPARAM(on as usize)), None) };
        }
        let language = app::LANGUAGES.iter().position(|l| l.0 == s.language);
        let speed = app::POINTER_SPEEDS.iter().position(|p| p.0 == s.pointer);
        let minutes = app::LIVE_MINUTES.iter().position(|m| m.0 == s.live_minutes);
        let keys = app::TALK_KEYS.iter().position(|k| k.0 == s.talk_keys);
        for (id, at) in [
            (ID_LANGUAGE, language),
            (ID_POINTER, speed),
            (ID_LIVE_MINUTES, minutes),
            (ID_TALK_KEYS, keys),
        ] {
            // SAFETY: a list of ours.
            unsafe { SendMessageW(item(ui.main, id), CB_SETCURSEL, Some(WPARAM(at.unwrap_or(0))), None) };
        }
        set_field(ui.main, ID_INSTRUCTIONS, &s.instructions.replace('\n', "\r\n"));
        show_key_state(ui, &s.model);
    }
    // SAFETY: our own window and controls.
    unsafe {
        SetWindowLongPtrW(ui.main, GWLP_USERDATA, settings as isize);
        for (page, controls) in ui.pages.iter().enumerate() {
            let show = if (page == 1) == settings { SW_SHOW } else { SW_HIDE };
            for c in controls {
                let _ = ShowWindow(*c, show);
            }
        }
        let _ = SetFocus(Some(item(ui.main, if settings { ID_MODEL } else { ID_ASK })));
        let _ = InvalidateRect(Some(ui.main), None, true);
    }
    refresh_home(ui);
}

fn show_key_state(ui: &Ui, model: &str) {
    let text = match app::key_env(model) {
        Some(env) if model.starts_with(app::PLAN_VENDOR) => {
            let who = if ui.plan.signed_in {
                &ui.plan.account
            } else {
                "ChatGPT: not signed in"
            };
            let key = if read_key(env).is_some() { "saved" } else { "none" };
            format!("{who} · OpenAI key, for speech only: {key}")
        }
        None => "Key: this model needs none".into(),
        Some(env) if read_key(env).is_some() => format!("{env}: saved. Type a new one to replace it."),
        Some(env) => format!("{env}: not saved yet"),
    };
    set_text(ui.main, ID_KEY_STATE, &text);
}

/// Run `freefall chatgpt <action>` on its own thread; ToUi::Plan has the result.
fn run_plan(ui: &mut Ui, action: &'static str) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if ui.plan_busy {
        return;
    }
    let python = std::env::current_exe().ok().and_then(|exe| brain::bundled_python(&exe));
    let Some(python) = python else {
        if action != "status" {
            append_history(ui.main, "ChatGPT sign-in needs the installed Freefall.");
        }
        return;
    };
    let child = brain::chatgpt_command(&python, action)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return append_history(ui.main, &format!("ChatGPT sign-in cannot start: {e}")),
    };
    let stdin = child.stdin.take();
    let held = if action == "login" {
        ui.plan_stdin = stdin;
        None
    } else {
        stdin
    };
    ui.plan_busy = true;
    show_plan(ui);
    let post = ui.post.clone();
    std::thread::spawn(move || {
        let result = child.wait_with_output().map_err(|e| e.to_string()).and_then(|o| {
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            app::Plan::outcome(o.status.success(), &text(&o.stdout), &text(&o.stderr))
        });
        drop(held);
        post(ToUi::Plan(action, result));
    });
}

/// The ChatGPT button says what a click does.
fn show_plan(ui: &Ui) {
    let text = if ui.plan_stdin.is_some() {
        "Cancel sign-in"
    } else if ui.plan.signed_in {
        "ChatGPT plan..."
    } else {
        "Continue with ChatGPT"
    };
    set_text(ui.main, ID_PLAN, text);
    // SAFETY: a button of ours. A click while its state is read would be lost.
    let _ = unsafe { EnableWindow(item(ui.main, ID_PLAN), !ui.plan_busy || ui.plan_stdin.is_some()) };
}

fn on_plan(ui: &mut Ui, action: &str, result: Result<app::Plan, String>) {
    ui.plan_busy = false;
    ui.plan_stdin = None;
    let plan = match result {
        Ok(plan) => plan,
        Err(e) => {
            show_plan(ui);
            append_history(ui.main, &e);
            if action != "status" {
                message_box(ui.main, &e, MB_OK | MB_ICONWARNING);
            }
            return;
        }
    };
    let models = item(ui.main, ID_MODEL);
    let mut model = get_text(ui.main, ID_MODEL);
    if plan.models != ui.plan.models {
        // SAFETY: a list of ours; the strings are copied. Emptying it empties its field.
        unsafe {
            SendMessageW(models, CB_RESETCONTENT, None, None);
            for m in plan.list() {
                SendMessageW(models, CB_ADDSTRING, None, Some(LPARAM(wide(&m).as_ptr() as isize)));
            }
        }
        set_field(ui.main, ID_MODEL, &model);
    }
    ui.plan = plan;
    show_plan(ui);
    if !ui.plan.note.is_empty() {
        append_history(ui.main, &ui.plan.note);
        if action != "status" {
            message_box(ui.main, &ui.plan.note, MB_OK | MB_ICONINFORMATION);
        }
    }
    if action == "login"
        && let Some(picked) = ui.plan.pick(&ui.settings.model)
    {
        model = picked;
        set_field(ui.main, ID_MODEL, &model);
        // A new model ends the running task: then it waits for Save.
        if ui.pill.busy() {
            append_history(ui.main, "Signed in with ChatGPT. Save in Settings to use it.");
        } else {
            ui.settings.model = model.clone();
            save_settings(&ui.settings);
            live_ended(ui, None);
            let _ = ui.worker.send(ToWorker::Reconfigure(Box::new(ui.settings.clone())));
            append_history(ui.main, &format!("Signed in with ChatGPT. Tasks use {model}."));
            refresh_home(ui);
        }
        if !ui.settings.plan_told {
            ui.settings.plan_told = true;
            save_settings(&ui.settings);
            message_box(
                ui.main,
                "You're using your ChatGPT plan.\n\nEligible usage in this app uses your ChatGPT plan. Manage usage in your ChatGPT settings.\n\nVoice is not part of the plan: it needs an OpenAI key, or the voice on this PC (Settings).",
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
    show_key_state(ui, model.trim());
}

/// The ChatGPT button: sign in, cancel that, or what a signed-in person can do.
fn plan_clicked(ui: &mut Ui) {
    if ui.plan_stdin.take().is_some() {
        return; // its end comes as ToUi::Plan
    }
    if !ui.plan.signed_in {
        return run_plan(ui, "login");
    }
    // SAFETY: a popup menu of ours, destroyed after use, under our own button.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(
            menu,
            MF_STRING | MF_GRAYED,
            0,
            &wide(&ui.plan.account.replace('&', "&&")),
        );
        let _ = AppendMenuW(menu, MF_STRING, 1, &wide(&tr("Manage usage")));
        let _ = AppendMenuW(menu, MF_STRING, 2, &wide(&tr("Sign out")));
        let mut r = RECT::default();
        let _ = GetWindowRect(item(ui.main, ID_PLAN), &mut r);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY;
        let chosen = TrackPopupMenu(menu, flags, r.left, r.bottom, Some(0), ui.main, None).0;
        let _ = DestroyMenu(menu);
        chosen
    };
    match chosen {
        1 => {
            if let Err(e) = win::launch::shell_open(app::USAGE_URL, None) {
                append_history(ui.main, &e);
            }
        }
        2 => run_plan(ui, "logout"),
        _ => {}
    }
}

/// The mode in use, its hint, the model line, and Send or Stop.
fn refresh_home(ui: &Ui) {
    let s = &ui.settings;
    for (i, m) in MODES.into_iter().enumerate() {
        let h = item(ui.main, ID_MODES + i as i32);
        if m == Mode::Drive {
            let name = if s.drive_allowed { "Drive" } else { "Drive (off)" };
            set_text(ui.main, ID_MODES + i as i32, name);
        }
        // SAFETY: our own button; its paint reads whether it is the one in use.
        unsafe {
            SetWindowLongPtrW(h, GWLP_USERDATA, (m == s.mode) as isize);
            let _ = InvalidateRect(Some(h), None, true);
        }
    }
    set_text(ui.main, ID_HINT, app::mode_name(s.mode).1);
    let model = match s.model.strip_prefix(app::PLAN_VENDOR) {
        Some(m) => format!("Using ChatGPT plan: {m}"),
        None => s.model.clone(),
    };
    set_text(ui.main, ID_FOOT, &format!("{model} · Esc twice stops"));
    let live = if ui.pill.live().is_some() { "End Live" } else { "Live" };
    set_text(ui.main, ID_LIVE, live);
    set_text(ui.pill_window, ID_MUTE, if ui.pill.muted() { "Unmute" } else { "Mute" });
    let busy = ui.pill.busy();
    let downloading = ui.updating == Some(true);
    set_text(ui.main, ID_UPDATE, if downloading { "Downloading…" } else { "Update" });
    let known = ui.update.is_some() || update_known(ui).is_some();
    let look = match known {
        _ if downloading => "Downloading…",
        true => "Update",
        false => ui.look,
    };
    set_text(ui.main, ID_LOOK, look);
    // SAFETY: our own button.
    let _ = unsafe { EnableWindow(item(ui.main, ID_LOOK), !downloading && look != LOOKING) };
    if !on_settings(ui.main) {
        let offer = downloading || known;
        // SAFETY: our own buttons.
        unsafe {
            let _ = ShowWindow(item(ui.main, ID_SEND), if busy { SW_HIDE } else { SW_SHOW });
            let _ = ShowWindow(item(ui.main, ID_STOP), if busy { SW_SHOW } else { SW_HIDE });
            let _ = ShowWindow(item(ui.main, ID_UPDATE), if offer { SW_SHOW } else { SW_HIDE });
            let _ = EnableWindow(item(ui.main, ID_UPDATE), !downloading);
        }
    }
}

fn save_from_window(ui: &mut Ui) {
    let model = get_text(ui.main, ID_MODEL).trim().to_string();
    let key = get_text(ui.main, ID_KEY).trim().to_string();
    // SAFETY: a check box of ours.
    let mut drive = unsafe { SendMessageW(item(ui.main, ID_DRIVE), BM_GETCHECK, None, None) }.0 == 1;
    if drive && !ui.settings.drive_allowed {
        drive = message_box(
            ui.main,
            "Drive mode uses your real mouse and keyboard, like a person. Touching the mouse or keyboard pauses it, and Esc twice stops everything. Allow it?",
            MB_YESNO | MB_ICONWARNING,
        ) == IDYES;
        if !drive {
            // SAFETY: a check box of ours.
            unsafe { SendMessageW(item(ui.main, ID_DRIVE), BM_SETCHECK, Some(WPARAM(0)), None) };
        }
    }
    // A key that cannot be saved is said; the other settings are still saved.
    if !key.is_empty() {
        match app::key_env(&model) {
            None => append_history(ui.main, "This model needs no key; the key was not saved."),
            Some(env) => match write_key(env, &key) {
                Ok(()) => {
                    set_field(ui.main, ID_KEY, "");
                    append_history(ui.main, &format!("Key saved as {env} in Credential Manager."));
                }
                Err(e) => append_history(ui.main, &e),
            },
        }
    }
    live_ended(ui, None); // its minutes count in what is saved below
    let mut s = ui.settings.clone();
    s.model = if model.is_empty() {
        app::DEMO_MODEL.into()
    } else {
        model
    };
    s.drive_allowed = drive;
    s.private = get_text(ui.main, ID_PRIVATE).trim().to_string();
    // SAFETY: a check box of ours.
    s.speak = unsafe { SendMessageW(item(ui.main, ID_SPEAK), BM_GETCHECK, None, None) }.0 == 1;
    if !s.speak {
        let _ = ui.voice.send(None);
    }
    // SAFETY: a list of ours; no choice is -1, which is no index.
    let chosen = |id| unsafe { SendMessageW(item(ui.main, id), CB_GETCURSEL, None, None) }.0 as usize;
    if let Some(l) = app::LANGUAGES.get(chosen(ID_LANGUAGE)) {
        s.language = l.0.into();
    }
    if let Some(p) = app::POINTER_SPEEDS.get(chosen(ID_POINTER)) {
        s.pointer = p.0;
    }
    if let Some(m) = app::LIVE_MINUTES.get(chosen(ID_LIVE_MINUTES)) {
        s.live_minutes = m.0;
    }
    s.instructions = get_text(ui.main, ID_INSTRUCTIONS).replace('\r', "").trim().into();
    if let Some(k) = app::TALK_KEYS.get(chosen(ID_TALK_KEYS)) {
        s.talk_keys = k.0.into();
    }
    // SAFETY: a check box of ours.
    s.update_check = unsafe { SendMessageW(item(ui.main, ID_UPDATE_CHECK), BM_GETCHECK, None, None) }.0 == 1;
    // SAFETY: a check box of ours.
    let local = unsafe { SendMessageW(item(ui.main, ID_LOCAL_VOICE), BM_GETCHECK, None, None) }.0 == 1;
    if local && !s.local_voice {
        get_voice(ui); // used once it is here
    } else if !local && (s.local_voice || ui.voice_stdin.is_some() || ui.voice_waits) {
        (s.local_voice, s.voice_asked) = (false, true);
        (ui.voice_stdin, ui.voice_waits) = (None, false); // ends a download
    }
    if !drive && s.mode == Mode::Drive {
        s.mode = Mode::DryRun;
    }
    if talk_name(ui.talk_keys) != s.talk_keys {
        talk_end(ui); // its keys may change under it
        ui.talk_keys = take_talk_keys(ui.main, &s.talk_keys);
        let now = talk_taken(&s.talk_keys, ui.talk_keys);
        append_history(
            ui.main,
            &now.unwrap_or_else(|| format!("To talk, hold {}.", s.talk_keys)),
        );
    }
    save_settings(&s);
    ui.settings = s.clone();
    let _ = ui.worker.send(ToWorker::Reconfigure(Box::new(s)));
    append_history(ui.main, "Saved. The next ask uses these settings.");
    show_page(ui, false);
}

/// The Copy the log button: its last lines, ready to paste.
fn log_clicked(ui: &mut Ui) {
    let copied = journal::tail(400)
        .ok_or_else(|| "there is no log".to_string())
        .and_then(|(path, text)| copy(ui.main, &text).map(|_| path));
    match copied {
        Ok(path) => message_box(
            ui.main,
            &format!(
                "The end of the log is copied: paste it (Ctrl+V) to the person who helps you.\n\nIt has the times, the kinds of steps and the error codes. It has none of your requests, the replies or what was typed, no sound, no picture and no key.\n\nCopy it from here rather than the file: an older version may have written your requests there.\n\nThe whole log is here:\n{}",
                path.display()
            ),
            MB_OK | MB_ICONINFORMATION,
        ),
        Err(e) => message_box(ui.main, &format!("Error: the log: {e}"), MB_OK | MB_ICONWARNING),
    };
}

/// Put `text` on the clipboard.
fn copy(owner: HWND, text: &str) -> Result<(), String> {
    let text = wide(text);
    let e = |e: windows::core::Error| e.message();
    // SAFETY: the block holds the whole text; Windows owns it once it is set.
    unsafe {
        OpenClipboard(Some(owner)).map_err(e)?;
        let set = || {
            EmptyClipboard()?;
            let block = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
            let to = GlobalLock(block) as *mut u16;
            if to.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(text.as_ptr(), to, text.len());
            let _ = GlobalUnlock(block);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(block.0)))
        };
        let done = set().map(|_| ()).map_err(e);
        let _ = CloseClipboard();
        done
    }
}

fn message_box(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: plain strings, our own window as owner.
    unsafe { MessageBoxW(Some(owner), &wide(&tr(text)), w!("Freefall"), style | MB_SETFOREGROUND) }
}

/// The disclosure, asked once before anything is sent (a typed ask or push
/// to talk) and again when who gets the data changes. False: the person said no.
fn disclosed(ui: &mut Ui) -> bool {
    let speech = read_key("OPENAI_API_KEY").is_some();
    if !ui.settings.needs_disclosure(speech) {
        return true;
    }
    let audience = ui.settings.audience(speech);
    if message_box(ui.main, &app::disclosure(&audience), MB_OKCANCEL | MB_ICONINFORMATION) != IDOK {
        return false;
    }
    ui.settings.disclosed_to = Some(audience);
    save_settings(&ui.settings);
    true
}

fn on_command(ui: &mut Ui, id: i32, code: u32) {
    match id {
        // Enter reaches here from the settings page too.
        ID_SEND if on_settings(ui.main) || ui.talking.is_some() => {}
        ID_SEND => {
            let text = get_text(ui.main, ID_ASK).trim().to_string();
            if text.is_empty() {
                return;
            }
            if !disclosed(ui) {
                return;
            }
            set_field(ui.main, ID_ASK, "");
            if ui.pill.busy() {
                hold(ui);
            }
            ask(ui, text);
        }
        ID_TALK | ID_TALK_SEND if code == BN_CLICKED => {
            if ui.talking.is_some() {
                talk_end(ui);
            } else {
                talk_start(ui, true);
            }
        }
        ID_LIVE if code == BN_CLICKED => live_clicked(ui),
        ID_MUTE if code == BN_CLICKED => mute_clicked(ui),
        ID_STOP => {
            draw_ink(ui, app::Ink::Clear);
            answer_confirm(ui, false); // the worker waits for it before it can stop
            ui.allowed.clear(); // not for a question already on its way
            let _ = ui.voice.send(None);
            live_ended(ui, None); // the microphone does not wait for the worker
            let _ = ui.worker.send(ToWorker::Stop);
        }
        ID_SETTINGS => {
            show_page(ui, true);
            run_plan(ui, "status"); // it can have ended meanwhile
        }
        ID_PLAN => plan_clicked(ui),
        ID_TASKS => tasks_clicked(ui),
        ID_UPDATE => update_clicked(ui),
        ID_LOG => log_clicked(ui),
        ID_LOOK => look_clicked(ui),
        ID_BACK => show_page(ui, false),
        ID_MODEL if code == CBN_EDITCHANGE => show_key_state(ui, get_text(ui.main, ID_MODEL).trim()),
        ID_MODEL if code == CBN_SELCHANGE => {
            // The list's text is not in the field yet.
            // SAFETY: a combo box of ours.
            let i = unsafe { SendMessageW(item(ui.main, ID_MODEL), CB_GETCURSEL, None, None) }.0;
            if let Some(m) = ui.plan.list().get(i as usize) {
                show_key_state(ui, m);
            }
        }
        _ if (ID_MODES..ID_MODES + 4).contains(&id) => {
            let m = MODES[(id - ID_MODES) as usize];
            if !app::modes(ui.settings.drive_allowed).contains(&m) {
                append_history(ui.main, "Drive is off: check \"Allow Drive mode\", then Save.");
                return show_page(ui, true);
            }
            if m != ui.settings.mode {
                ui.settings.mode = m;
                save_settings(&ui.settings);
                live_ended(ui, None);
                let _ = ui.worker.send(ToWorker::Mode(m));
                show_pill(ui);
                refresh_home(ui);
            }
        }
        ID_SAVE => save_from_window(ui),
        ID_NOW | ID_CANCEL => answer_confirm(ui, id == ID_NOW),
        _ => {}
    }
}

fn answer_confirm(ui: &mut Ui, approved: bool) {
    answer(ui, Some(approved));
}

/// None: they correct the task instead.
fn answer(ui: &mut Ui, approved: Option<bool>) {
    let Some((reply, until, _)) = ui.pending.take() else {
        return;
    };
    let _ = reply.send(approved.map(|yes| yes && Instant::now() < until)); // a late Now is no
    // SAFETY: our own timer.
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_COUNTDOWN);
    }
    ui.pill.answered();
    show_pill(ui);
}

fn countdown_tick(ui: &mut Ui) {
    let Some((_, until, _)) = &ui.pending else { return };
    if Instant::now() >= *until {
        return answer_confirm(ui, false); // as on macOS: no choice, not done
    }
    show_pill(ui);
}

/// The window in front and its title: a grant holds only there, not in another
/// app, dialog or browser tab, where the same Return could send or delete.
fn place() -> (isize, String) {
    let mut title = [0u16; 256];
    // SAFETY: plain queries; a window that is gone gives an empty title.
    unsafe {
        let h = GetForegroundWindow();
        let n = GetWindowTextW(h, &mut title).max(0) as usize;
        (h.0 as isize, String::from_utf16_lossy(&title[..n]))
    }
}

/// The grant this question can give, and where it holds. Drive only:
/// elsewhere the keys do not go to the window in front.
fn may_allow(ui: &Ui, summary: &str) -> Option<(app::Grant, (isize, String))> {
    // The program that has the keyboard: a web panel inside Excel is another.
    let mut thread = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain reads into a valid out pointer.
    let front = unsafe {
        let _ = GetGUIThreadInfo(0, &mut thread);
        if thread.hwndFocus.is_invalid() {
            GetForegroundWindow()
        } else {
            thread.hwndFocus
        }
    };
    let front = win::probe::owner_of(front).0;
    let program = win::probe::image_path(front).unwrap_or_default();
    let grant = app::grant(summary, &program).filter(|_| ui.settings.mode == Mode::Drive)?;
    let at = match grant {
        app::Grant::Site(_) => Default::default(), // a link needs no window
        _ => place(),
    };
    Some((grant, at))
}

fn show_confirm(ui: &mut Ui, summary: String, seconds: f64, reply: Sender<Option<bool>>) {
    if let Some((old, _, _)) = ui.pending.take() {
        let _ = old.send(Some(false));
    }
    if may_allow(ui, &summary).is_some_and(|grant| ui.allowed.contains(&grant)) {
        let _ = reply.send(Some(true));
        return;
    }
    ui.pending = Some((reply, Instant::now() + Duration::from_secs_f64(seconds), summary));
    ui.pill.ask();
    // SAFETY: a timer on our own window.
    unsafe { SetTimer(Some(ui.main), TIMER_COUNTDOWN, 200, None) };
    if !show_pill(ui) {
        // Never asked with part of the question missing.
        answer_confirm(ui, false);
        append_history(
            ui.main,
            "Freefall did not do it: the question does not fit on the screen.",
        );
    }
}

/// Back inside its monitor after it grew, unless the person is moving it.
fn keep_on_screen(h: HWND) {
    let mut thread = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let mut screen = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut r = RECT::default();
    // SAFETY: valid out pointers and our own window.
    unsafe {
        let _ = GetGUIThreadInfo(0, &mut thread);
        if thread.flags.contains(GUI_INMOVESIZE)
            || !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool()
            || GetWindowRect(h, &mut r).is_err()
        {
            return;
        }
        let area = screen.rcWork;
        let x = r.left.min(area.right - (r.right - r.left) - 12).max(area.left);
        let y = r.top.min(area.bottom - (r.bottom - r.top) - 12).max(area.top);
        let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn work_area() -> RECT {
    let mut area = RECT::default();
    // SAFETY: valid out pointer.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut _ as *mut _),
            Default::default(),
        );
    }
    area
}

/// Windows' "Animation effects" setting.
fn animated() -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: valid out pointer.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut _),
            Default::default(),
        );
    }
    on.as_bool()
}

const WRAP: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_WORDBREAK.0 | DT_EDITCONTROL.0);

/// Show the pill as its state says, or hide it: at the bottom of the screen,
/// as wide as its text. While the window shows the same thing, only for
/// listening, questions and a task on hold. False: the text does not fit on the screen.
fn show_pill(ui: &mut Ui) -> bool {
    refresh_home(ui);
    let (h, phase) = (ui.pill_window, ui.pill.phase);
    let urgent = matches!(
        phase,
        Phase::Listening { .. } | Phase::Confirm | Phase::Held | Phase::Naming
    ) || ui.pill.live().is_some(); // always seen while the microphone is on
    // SAFETY: our own windows, timers and controls throughout; the region is
    // the window's once set, the device context is released.
    unsafe {
        if phase == Phase::Hidden || (!urgent && IsWindowVisible(ui.main).as_bool()) {
            let _ = ShowWindow(h, SW_HIDE);
            let _ = KillTimer(Some(ui.main), TIMER_PILL);
            return true;
        }
        let (main, hint) = match &ui.pending {
            Some((_, until, summary)) => {
                let left = until.saturating_duration_since(Instant::now()).as_secs_f64();
                (app::countdown_text(summary, left), ui.pill.text().1)
            }
            None => ui.pill.text(),
        };
        let buttons: &[(i32, i32)] = match phase {
            Phase::Confirm if ui.pending.as_ref().is_some_and(|(_, _, s)| may_allow(ui, s).is_some()) => {
                &[(ID_CANCEL, 76), (ID_ALLOW_TASK, 150), (ID_NOW, 64)]
            }
            Phase::Confirm => &[(ID_CANCEL, 76), (ID_NOW, 64)],
            Phase::Listening { click: true } => &[(ID_TALK_SEND, 64)],
            Phase::Held if ui.pill.waits() => &[(ID_STOP, 64), (ID_RESUME, 84)],
            Phase::Live => &[(ID_MUTE, 76), (ID_LIVE, 84)],
            Phase::Working if ui.pill.live().is_some() => &[(ID_MUTE, 76), (ID_CORRECT, 80)],
            Phase::Working | Phase::Held => &[(ID_CORRECT, 80)],
            Phase::Naming => &[(ID_CANCEL, 76), (ID_KEEP, 84)],
            Phase::Done { ok: true } if ui.last_task.is_some() => &[(ID_KEEP, 84)],
            _ => &[],
        };
        let dpi = screen_dpi(h);
        if PILL.with(|p| p.borrow().0.dpi != dpi) {
            rescale(h, dpi);
        }
        let px = |v| scale(v, dpi);
        let button_w = |&(id, w): &(i32, i32)| {
            let (dc, mut r) = (GetDC(Some(h)), RECT::default());
            let flags = DT_CALCRECT | DT_SINGLELINE;
            look::text(dc, &get_text(h, id), font(Font::Strong, dpi), look::CARD, &mut r, flags);
            ReleaseDC(Some(h), dc);
            px(w).max(r.right + px(28))
        };
        let buttons: Vec<(i32, i32)> = buttons.iter().map(|b| (b.0, button_w(b))).collect();
        let area = work_area();
        let (area_w, area_h) = (area.right - area.left - px(48), area.bottom - area.top - px(48));
        let dc = GetDC(Some(h));
        let mut hr = RECT::default();
        if !hint.is_empty() {
            look::text(
                dc,
                &hint,
                font(Font::Body, dpi),
                look::DARK_HINT,
                &mut hr,
                DT_CALCRECT | DT_SINGLELINE,
            );
        }
        let left = px(48);
        let mut side = px(20);
        if !hint.is_empty() {
            side += hr.right + px(12);
        }
        side += buttons.iter().map(|(_, w)| w + px(8)).sum::<i32>();
        let field_w = if ui.pill.types() { px(230) } else { 0 };
        if field_w > 0 {
            side += field_w + px(8);
        }
        let mut fits = false;
        let mut mr = RECT::default();
        for width in [px(640).min(area_w), area_w] {
            mr = RECT {
                right: width - left - side,
                ..Default::default()
            };
            look::text(
                dc,
                &main,
                font(Font::Large, dpi),
                look::CARD,
                &mut mr,
                DT_CALCRECT | WRAP,
            );
            fits = mr.bottom + px(24) <= area_h && mr.right <= width - left - side;
            if fits {
                break;
            }
        }
        ReleaseDC(Some(h), dc);
        // Even steps, so a countdown digit does not move the pill.
        let mut text_w = (mr.right + px(16)) / px(16) * px(16);
        if ui.pill.live().is_some() {
            // One width all along: its words change several times a second.
            text_w = text_w.max(px(640).min(area_w) - left - side);
        }
        let (w, height) = (left + text_w + side, (mr.bottom + px(24)).max(px(52)));
        let middle = |inner: i32| (height - inner) / 2;
        let parts = PillParts {
            phase,
            main: RECT {
                left,
                top: middle(mr.bottom),
                right: left + text_w,
                bottom: middle(mr.bottom) + mr.bottom + px(4),
            },
            hint: RECT {
                left: left + text_w + px(12),
                top: 0,
                right: w,
                bottom: height,
            },
            field: RECT {
                left: left + text_w,
                top: middle(px(36)),
                right: left + text_w + field_w,
                bottom: middle(px(36)) + px(36),
            },
            tick: PILL.with(|p| p.borrow().0.tick),
            dpi,
        };
        let field = item(h, ID_PILL_FIELD);
        if field_w > 0 {
            let naming = phase == Phase::Naming;
            let cue = wide(&tr(if naming {
                "For example: my music"
            } else {
                "What should change?"
            }));
            SendMessageW(
                field,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
            let r = parts.field;
            let _ = SetWindowPos(
                field,
                None,
                r.left + px(10),
                r.top + px(9),
                field_w - px(20),
                px(20),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        } else {
            let _ = ShowWindow(field, SW_HIDE);
        }
        let changed = PILL.with(|p| {
            let new = (parts, main, hint);
            let changed = *p.borrow() != new;
            *p.borrow_mut() = new;
            changed
        });

        let mut x = w - px(8);
        for id in [
            ID_KEEP,
            ID_NOW,
            ID_ALLOW_TASK,
            ID_CANCEL,
            ID_TALK_SEND,
            ID_LIVE,
            ID_CORRECT,
            ID_MUTE,
            ID_RESUME,
            ID_STOP,
        ] {
            let b = item(h, id);
            match buttons.iter().find(|(i, _)| *i == id) {
                Some((_, bw)) => {
                    x -= *bw;
                    let _ = SetWindowPos(
                        b,
                        None,
                        x,
                        middle(px(36)),
                        *bw,
                        px(36),
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    x -= px(8);
                }
                None => {
                    let _ = ShowWindow(b, SW_HIDE);
                }
            }
        }
        let mut old = RECT::default();
        let _ = GetWindowRect(h, &mut old);
        let resized = (old.right - old.left, old.bottom - old.top) != (w, height);
        if resized {
            let round = px(52);
            SetWindowRgn(
                h,
                Some(CreateRoundRectRgn(0, 0, w + 1, height + 1, round, round)),
                false,
            );
        }
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            (area.left + area.right - w) / 2,
            area.bottom - height - px(18),
            w,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if resized {
            // Its buttons too: the old shape cut what they drew.
            let _ = RedrawWindow(Some(h), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN);
        } else if changed {
            let _ = InvalidateRect(Some(h), None, false);
        }

        if matches!(phase, Phase::Listening { .. } | Phase::Working | Phase::Live) && animated() {
            SetTimer(Some(ui.main), TIMER_PILL, 120, None);
        } else {
            let _ = KillTimer(Some(ui.main), TIMER_PILL);
        }
        match ui.pill.linger() {
            Some(s) => {
                // Time to reach the Save button too.
                let s = if buttons.is_empty() { s } else { s.max(8.0) };
                SetTimer(Some(ui.main), TIMER_PILL_END, (s * 1000.0) as u32, None);
            }
            None => {
                let _ = KillTimer(Some(ui.main), TIMER_PILL_END);
            }
        }
        fits
    }
}

/// The next step of the pill's animation.
fn pill_tick(ui: &mut Ui) {
    PILL.with(|p| {
        let tick = &mut p.borrow_mut().0.tick;
        *tick = tick.wrapping_add(1);
    });
    // SAFETY: our own window: the part left of the text.
    unsafe {
        let mark = RECT {
            right: scale(48, screen_dpi(ui.pill_window)),
            bottom: 4096,
            ..Default::default()
        };
        let _ = InvalidateRect(Some(ui.pill_window), Some(&mark), false);
    }
}

fn pill_end(ui: &mut Ui) {
    // SAFETY: our own timer.
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_PILL_END);
    }
    if matches!(ui.pill.phase, Phase::Done { .. }) {
        ui.pill.hide();
        show_pill(ui);
    }
}

/// The mark left of the pill's text: a level meter, dots, a tick or a cross.
fn pill_mark(dc: HDC, p: &PillParts, r: &RECT, dpi: u32) {
    let px = |v| scale(v, dpi);
    let (cx, cy) = (px(28), (r.top + r.bottom) / 2);
    let bar = |x: i32, half: i32, w: i32, color| {
        let r = RECT {
            left: x,
            top: cy - half,
            right: x + w,
            bottom: cy + half,
        };
        look::card(dc, &r, color, color, w);
    };
    let stroke = |points: &[POINT], color| {
        // SAFETY: a pen made, used and deleted here.
        unsafe {
            let pen = CreatePen(PS_SOLID, px(3), color);
            let old = SelectObject(dc, pen.into());
            let _ = Polyline(dc, points);
            SelectObject(dc, old);
            let _ = DeleteObject(pen.into());
        }
    };
    let at = |x: i32, y: i32| POINT {
        x: cx + px(x),
        y: cy + px(y),
    };
    match p.phase {
        Phase::Listening { .. } | Phase::Live => {
            // shortcut: it moves by itself, not with the voice; feed it the
            // level from `record` if people ask whether the microphone hears them.
            const WAVE: [i32; 6] = [5, 9, 12, 8, 11, 6];
            for i in 0..5 {
                let half = WAVE[(i + p.tick as usize) % WAVE.len()];
                bar(cx + px(i as i32 * 6 - 14), px(half), px(3), look::DARK_RED);
            }
        }
        Phase::Working => {
            for i in 0..3 {
                let on = p.tick / 2 % 3 == i;
                let color = if on { look::DARK_BLUE } else { look::DARK_LINE };
                bar(cx + px(i as i32 * 9 - 12), px(3), px(6), color);
            }
        }
        Phase::Done { ok: true } => stroke(&[at(-8, 0), at(-2, 6), at(8, -6)], look::DARK_GREEN),
        Phase::Done { ok: false } => {
            stroke(&[at(-6, -6), at(6, 6)], look::DARK_RED);
            stroke(&[at(-6, 6), at(6, -6)], look::DARK_RED);
        }
        Phase::Held => {
            bar(cx - px(7), px(8), px(5), look::DARK_BLUE);
            bar(cx + px(2), px(8), px(5), look::DARK_BLUE);
        }
        Phase::Confirm | Phase::Naming | Phase::Hidden => bar(cx - px(5), px(5), px(10), look::DARK_BLUE),
    }
}

extern "system" fn pill_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DPICHANGED => {
            // Later: `show_pill` may be what moved it to the other monitor.
            // SAFETY: a message to our own window.
            let _ = unsafe { PostMessageW(Some(h), WM_DISPLAYCHANGE, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        // Another main screen or size, or the taskbar moved.
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            with_ui(show_pill);
            LRESULT(0)
        }
        WM_PAINT => {
            let (p, main, hint) = PILL.with(|p| p.borrow().clone());
            // SAFETY: painting our own window between BeginPaint and EndPaint.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let screen = BeginPaint(h, &mut ps);
                // Drawn aside and shown at once: else it blinks at each word.
                let mut dc = HDC::default();
                let aside = BeginBufferedPaint(screen, &ps.rcPaint, BPBF_COMPATIBLEBITMAP, None, &mut dc);
                if aside == 0 {
                    dc = screen;
                }
                let mut r = RECT::default();
                let _ = GetClientRect(h, &mut r);
                look::fill(dc, &ps.rcPaint, look::DARK);
                let dpi = screen_dpi(h);
                pill_mark(dc, &p, &r, dpi);
                if p.field.right > p.field.left {
                    look::card(dc, &p.field, look::CARD, look::CARD, scale(10, dpi));
                }
                let (mut mr, mut hr) = (p.main, p.hint);
                look::text(dc, &main, font(Font::Large, dpi), look::CARD, &mut mr, WRAP);
                look::text(
                    dc,
                    &hint,
                    font(Font::Body, dpi),
                    look::DARK_HINT,
                    &mut hr,
                    DT_SINGLELINE | DT_VCENTER,
                );
                if aside != 0 {
                    let _ = EndBufferedPaint(aside, true);
                }
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1), // WM_PAINT fills it
        WM_DRAWITEM => {
            // SAFETY: Windows passes a DRAWITEMSTRUCT for our button.
            let d = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
            let kind = if matches!(
                d.CtlID as i32,
                ID_CANCEL | ID_ALLOW_TASK | ID_CORRECT | ID_STOP | ID_LIVE | ID_MUTE
            ) {
                Kind::Dark
            } else {
                Kind::Primary
            };
            look::button(d, kind, look::DARK, screen_dpi(h));
            LRESULT(1)
        }
        // A click on the pill leaves the app in front where it is.
        // Its field is for typing.
        WM_MOUSEACTIVATE => {
            let mut p = POINT::default();
            // SAFETY: plain queries.
            let on_field = unsafe { GetCursorPos(&mut p).is_ok() && WindowFromPoint(p) == item(h, ID_PILL_FIELD) };
            if on_field {
                focus_field(h);
            }
            LRESULT(if on_field { MA_ACTIVATE } else { MA_NOACTIVATE } as isize)
        }
        WM_COMMAND => {
            let (id, code) = ((wp.0 & 0xFFFF) as i32, (wp.0 >> 16) as u32);
            with_ui(|ui| match id {
                // Esc in the field is IDCANCEL.
                ID_CANCEL | 2 if ui.pill.phase == Phase::Naming => {
                    ui.pill.hide();
                    give_back(ui);
                    show_pill(ui);
                }
                ID_KEEP | ID_SEND if ui.pill.phase == Phase::Naming => keep_task(ui),
                ID_KEEP => name_task(ui),
                ID_NOW | ID_CANCEL => answer_confirm(ui, id == ID_NOW),
                ID_ALLOW_TASK => {
                    if let Some((_, until, summary)) = &ui.pending
                        && Instant::now() < *until
                        && let Some(grant) = may_allow(ui, summary)
                    {
                        ui.allowed.push(grant);
                    }
                    answer_confirm(ui, true);
                }
                ID_TALK_SEND | ID_STOP | ID_LIVE | ID_MUTE => on_command(ui, id, code),
                ID_CORRECT => correct(ui),
                // Enter in the field is ID_SEND.
                ID_RESUME | ID_SEND if ui.pill.waits() => resume(ui),
                _ => {}
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            with_ui(|ui| answer_confirm(ui, false));
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// Freefall's own pointer: a blue arrow that glides to where each command acts.
/// It is a picture; the person's pointer is not touched by it. A command with
/// no place on the screen (keys, typing) leaves it where it is.
fn show_point(ui: &mut Ui, at: Option<[f64; 2]>, line: String) {
    let Some(to) = at else {
        if line.is_empty() {
            ui.point = None;
            // SAFETY: our own window and timer.
            unsafe {
                let _ = KillTimer(Some(ui.main), TIMER_GLIDE);
                let _ = ShowWindow(ui.overlay, SW_HIDE);
            }
        }
        return;
    };
    if ui.point.is_none() {
        ui.pointer = to; // first shown where it acts
    }
    ui.point = Some((to, line));
    // SAFETY: our own window and timer.
    unsafe {
        let _ = InvalidateRect(Some(ui.overlay), None, true);
        SetTimer(Some(ui.main), TIMER_GLIDE, 15, None);
    }
    glide_tick(ui);
}

fn glide_tick(ui: &mut Ui) {
    let Some((to, _)) = ui.point else { return };
    ui.pointer = app::glide(ui.pointer, to);
    // SAFETY: our own layered window and timer.
    unsafe {
        let dpi = screen_dpi(ui.overlay);
        let _ = SetWindowPos(
            ui.overlay,
            Some(HWND_TOPMOST),
            ui.pointer[0] as i32 - scale(1, dpi),
            ui.pointer[1] as i32 - scale(1, dpi),
            scale(POINTER_SIZE[0], dpi),
            scale(POINTER_SIZE[1], dpi),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if ui.pointer == to {
            let _ = KillTimer(Some(ui.main), TIMER_GLIDE);
        }
    }
}

fn drain_worker(ui: &mut Ui) {
    while let Ok(m) = ui.from_worker.try_recv() {
        on_worker(ui, m);
        if ui.voice_waits {
            voice_ready(ui);
        }
    }
}

fn on_worker(ui: &mut Ui, m: ToUi) {
    let news = !matches!(m, ToUi::Note(_) | ToUi::Point(Some(_), _) | ToUi::Ink(_));
    ui.pill.on(&m);
    match m {
        // The brain's "Listening" means ready; here the word is kept for recording.
        ToUi::Status(s) if s == "Listening" => set_text(ui.main, ID_STATUS, "Ready"),
        ToUi::Status(s) => set_text(ui.main, ID_STATUS, &s),
        ToUi::Line(l) | ToUi::Note(l) if !l.is_empty() => append_history(ui.main, &l),
        ToUi::Line(_) | ToUi::Note(_) | ToUi::MicOn => {}
        ToUi::Halted(why) => {
            stop_recording(ui);
            append_history(ui.main, &why);
            set_text(ui.main, ID_STATUS, "Idle");
            ui.pill.fail(&why);
            ui.allowed.clear();
            show_point(ui, None, String::new());
        }
        ToUi::Say(text) => {
            append_said(ui.main, &text);
            // OpenAI's Live would hear the reply and answer it; the voice on
            // this PC hears nothing meanwhile.
            let live = ui.pill.live().is_some();
            if if live {
                ui.settings.local_voice
            } else {
                ui.settings.speak
            } {
                let _ = ui.voice.send(Some(text));
            }
        }
        ToUi::Point(at, line) => show_point(ui, at, line),
        ToUi::Confirm {
            summary,
            seconds,
            reply,
        } => return show_confirm(ui, summary, seconds, reply),
        ToUi::Idle => {
            // In Live a yes holds until Live ends, over every task in it.
            if ui.pill.live().is_none() {
                ui.allowed.clear();
            }
            show_point(ui, None, String::new());
        }
        ToUi::Voice(run, news) => on_voice(ui, run, news),
        ToUi::Ink(ink) => draw_ink(ui, ink),
        ToUi::Held(_) => {}
        ToUi::Live(app::Live::On) => live_began(ui),
        ToUi::Live(app::Live::Off(why)) => live_ended(ui, why),
        ToUi::Live(app::Live::Text { mine, text, done }) => {
            if done && !text.trim().is_empty() {
                append_said(ui.main, &format!("{}{}", if mine { "> " } else { "" }, text.trim()));
            }
        }
        ToUi::Live(app::Live::Muted(_)) => {} // the bar says it
        ToUi::Live(app::Live::Cost(_, refused)) => {
            live_count(ui);
            if let Some(code) = refused {
                let who = if ui.settings.local_voice { "" } else { "OpenAI said " };
                append_history(ui.main, &format!("Error: Live: {who}{code}"));
            }
        }
        ToUi::Plan(action, result) => return on_plan(ui, action, result),
        ToUi::Finished(request) => {
            let keep = !request.trim().is_empty() && !saved::has(&ui.saved, &request);
            ui.last_task = keep.then_some(request);
            return; // its "Done" line comes next
        }
        ToUi::Update(result) => return on_update(ui, result),
    }
    if news {
        show_pill(ui);
    }
}

fn toggle_main(main: HWND) {
    // SAFETY: our own window; shown above the notification area.
    unsafe {
        if IsWindowVisible(main).as_bool() {
            let _ = ShowWindow(main, SW_HIDE);
            return;
        }
        let area = work_area();
        let mut r = RECT::default();
        let _ = GetWindowRect(main, &mut r);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let _ = SetWindowPos(
            main,
            Some(HWND_TOPMOST),
            area.right - w - 12,
            area.bottom - h - 12,
            0,
            0,
            SWP_NOSIZE,
        );
        let _ = ShowWindow(main, SW_SHOW);
        let _ = SetForegroundWindow(main);
        if !on_settings(main) {
            let _ = SetFocus(Some(item(main, ID_ASK)));
        }
    }
}

fn tray_menu(main: HWND) {
    // SAFETY: a popup menu of ours, destroyed after use.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, ID_OPEN, &wide(&tr("Open Freefall")));
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, &wide(&tr("Quit")));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(main);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, Some(0), main, None).0 as usize;
        let _ = DestroyMenu(menu);
        match chosen {
            ID_OPEN => {
                toggle_main(main);
                with_ui(show_pill);
            }
            ID_QUIT => {
                let _ = DestroyWindow(main);
            }
            _ => {}
        }
    }
}

fn hide_main(main: HWND) -> LRESULT {
    // SAFETY: our own window.
    unsafe {
        let _ = ShowWindow(main, SW_HIDE);
    }
    with_ui(show_pill);
    LRESULT(0)
}

/// The boxes behind the controls of the page that shows.
fn paint_main(h: HWND) {
    // SAFETY: painting our own window between BeginPaint and EndPaint.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let dpi = GetDpiForWindow(h);
        let boxed = |r: [i32; 4], inside, edge| {
            let [x, y, w, hh] = r.map(|v| scale(v, dpi));
            let r = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + hh,
            };
            look::card(dc, &r, inside, edge, scale(10, dpi));
        };
        look::fill(dc, &ps.rcPaint, look::BACK);
        if on_settings(h) {
            for r in SETTINGS_CARDS {
                boxed(r, look::CARD, look::TRAY);
            }
            for r in FIELDS {
                boxed(r, look::CARD, look::DARK_LINE);
            }
        } else {
            boxed(MODE_TRAY, look::TRAY, look::TRAY);
            boxed(HOME_CARDS[0], look::CARD, look::TRAY);
            boxed(HOME_CARDS[1], look::CARD, look::DARK_LINE);
        }
        let _ = EndPaint(h, &ps);
    }
}

extern "system" fn main_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_WAKE => {
            with_ui(drain_worker);
            LRESULT(0)
        }
        WM_TRAY => {
            match lp.0 as u32 {
                WM_LBUTTONUP => {
                    with_ui(note_front);
                    toggle_main(h);
                    with_ui(show_pill); // it shows only what the window does not
                }
                WM_RBUTTONUP => tray_menu(h),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let (id, code) = ((wp.0 & 0xFFFF) as i32, (wp.0 >> 16) as u32);
            with_ui(|ui| {
                on_command(ui, id, code);
                drain_worker(ui); // what arrived while a message box was up
            });
            LRESULT(0)
        }
        WM_HOTKEY if wp.0 as i32 == HOTKEY_TALK => {
            with_ui(|ui| talk_start(ui, false));
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_TALK => with_ui(talk_poll),
                TIMER_COUNTDOWN => with_ui(countdown_tick),
                TIMER_PILL => with_ui(pill_tick),
                TIMER_PILL_END => with_ui(pill_end),
                TIMER_GLIDE => with_ui(glide_tick),
                TIMER_UPDATE => with_ui(update_daily),
                _ => None,
            };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: Windows passes the rectangle it suggests on the new monitor.
            unsafe {
                let r = &*(lp.0 as *const RECT);
                let (w, hh) = (r.right - r.left, r.bottom - r.top);
                let _ = SetWindowPos(h, None, r.left, r.top, w, hh, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            fit(h, MAIN_SIZE[0], MAIN_SIZE[1]);
            // SAFETY: a plain query on our own window.
            rescale(h, unsafe { GetDpiForWindow(h) });
            keep_on_screen(h);
            // SAFETY: repaints our own window.
            let _ = unsafe { RedrawWindow(Some(h), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN) };
            LRESULT(0)
        }
        WM_CLOSE => hide_main(h), // Quit is in the icon's menu
        WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_MINIMIZE as usize => hide_main(h),
        WM_PAINT => {
            paint_main(h);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1), // WM_PAINT fills it
        WM_DRAWITEM => {
            // SAFETY: Windows passes a DRAWITEMSTRUCT for our button; the
            // mode buttons keep whether they are in use (refresh_home).
            let d = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
            let used = unsafe { GetWindowLongPtrW(d.hwndItem, GWLP_USERDATA) } != 0;
            let (kind, behind) = match d.CtlID as i32 {
                ID_SEND | ID_SAVE | ID_UPDATE => (Kind::Primary, look::BACK),
                ID_STOP => (Kind::Danger, look::BACK),
                id if (ID_MODES..ID_MODES + 4).contains(&id) => (Kind::Segment(used), look::TRAY),
                _ => (Kind::Plain, look::BACK),
            };
            // SAFETY: a plain query on our own window.
            look::button(d, kind, behind, unsafe { GetDpiForWindow(h) });
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            let dc = HDC(wp.0 as *mut _);
            // SAFETY: a control of ours and its device context.
            let id = unsafe { GetDlgCtrlID(HWND(lp.0 as *mut _)) };
            let mut r = RECT::default();
            let mut top = POINT::default();
            unsafe {
                let _ = GetWindowRect(HWND(lp.0 as *mut _), &mut r);
                (top.x, top.y) = (r.left, r.top);
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut top);
            }
            let title = scale(50, unsafe { GetDpiForWindow(h) });
            let back = if msg == WM_CTLCOLOREDIT || (on_settings(h) && top.y >= title) {
                look::CARD
            } else {
                look::BACK
            };
            let hint = matches!(id, ID_HINT | ID_STATUS | ID_FOOT);
            // SAFETY: the device context Windows gave for the control.
            unsafe {
                SetTextColor(dc, if hint { look::HINT } else { look::TEXT });
                SetBkColor(dc, back);
            }
            LRESULT(look::brush(dc, back).0 as isize)
        }
        WM_DESTROY => {
            with_ui(|ui| {
                live_ended(ui, None);
                let _ = ui.worker.send(ToWorker::Quit);
                answer_confirm(ui, false);
            });
            // SAFETY: removes our icon, ends the loop.
            unsafe {
                let nid = NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: h,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        // SAFETY: default handling for everything else.
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

extern "system" fn overlay_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_PAINT {
        // SAFETY: default handling.
        return unsafe { DefWindowProcW(h, msg, wp, lp) };
    }
    let label: String = with_ui(|ui| ui.point.as_ref().map(|(_, l)| l.chars().take(48).collect()))
        .flatten()
        .unwrap_or_default();
    // SAFETY: painting our own window between BeginPaint and EndPaint; GDI
    // objects created here are deleted here.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &ps.rcPaint, key);
        let dpi = screen_dpi(h);
        let px = |v| scale(v, dpi);
        let blue = CreateSolidBrush(look::ACCENT);
        let edge = CreatePen(PS_SOLID, px(1), look::CARD);
        let old = (SelectObject(dc, blue.into()), SelectObject(dc, edge.into()));
        // The tip is the window's first corner (glide_tick).
        let arrow = [[1, 1], [1, 19], [5, 15], [8, 22], [12, 20], [9, 14], [15, 14]];
        let _ = Polygon(dc, &arrow.map(|[x, y]| POINT { x: px(x), y: px(y) }));
        if !label.is_empty() {
            let f = font(Font::Body, dpi);
            let mut r = RECT::default();
            look::text(dc, &label, f, look::CARD, &mut r, DT_CALCRECT | DT_SINGLELINE);
            let right = (px(26) + r.right).min(px(POINTER_SIZE[0]) - px(7));
            let _ = RoundRect(dc, px(18), px(18), right + px(7), px(42), px(10), px(10));
            let mut r = RECT {
                left: px(25),
                top: px(18),
                right,
                bottom: px(42),
            };
            look::text(dc, &label, f, look::CARD, &mut r, DT_SINGLELINE | DT_VCENTER);
        }
        SelectObject(dc, old.0);
        SelectObject(dc, old.1);
        let _ = DeleteObject(key.into());
        let _ = DeleteObject(blue.into());
        let _ = DeleteObject(edge.into());
        let _ = EndPaint(h, &ps);
    }
    LRESULT(0)
}

/// `app::icon_pixels` as an icon (32-bit with alpha).
fn freefall_icon(size: i32) -> HICON {
    let px = app::icon_pixels(size as u32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top row first
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: a DIB of size*size 32-bit pixels filled from `px`; both bitmaps
    // are copied into the icon and deleted here.
    unsafe {
        let mut bits = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
        };
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

/// `[x, y, w, h]` of all monitors together, physical pixels.
fn virtual_screen() -> [i32; 4] {
    // SAFETY: plain metrics.
    unsafe {
        [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ]
    }
}

/// Add Guide ink (shown until `clear`, the next ask or Stop).
fn draw_ink(ui: &mut Ui, ink: app::Ink) {
    match ink {
        app::Ink::Clear => ui.inks.clear(),
        other => ui.inks.push(other),
    }
    let [x, y, w, h] = virtual_screen();
    // SAFETY: our own layered window.
    unsafe {
        if ui.inks.is_empty() {
            let _ = ShowWindow(ui.ink, SW_HIDE);
        } else {
            let _ = SetWindowPos(ui.ink, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(ui.ink), None, true);
        }
    }
}

extern "system" fn ink_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_PAINT {
        // SAFETY: default handling.
        return unsafe { DefWindowProcW(h, msg, wp, lp) };
    }
    let inks = with_ui(|ui| ui.inks.clone()).unwrap_or_default();
    let [ox, oy, _, _] = virtual_screen();
    let p = |q: [f64; 2]| (q[0] as i32 - ox, q[1] as i32 - oy);
    // SAFETY: painting our own window between BeginPaint and EndPaint; the
    // pen is created and deleted here, the null brush is a stock object.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &ps.rcPaint, key);
        let pen = CreatePen(PS_SOLID, 4, COLORREF(0x00F5_8A3B));
        let old_pen = SelectObject(dc, pen.into());
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        for ink in &inks {
            match *ink {
                app::Ink::Circle { center, radius } => {
                    let ((x, y), r) = (p(center), radius as i32);
                    let _ = Ellipse(dc, x - r, y - r, x + r, y + r);
                }
                app::Ink::Arrow { from, to } => {
                    let ((x1, y1), (x2, y2)) = (p(from), p(to));
                    let _ = MoveToEx(dc, x1, y1, None);
                    let _ = LineTo(dc, x2, y2);
                    // The head: two 14 px strokes at 30 degrees from the shaft.
                    let back = ((y1 - y2) as f64).atan2((x1 - x2) as f64);
                    for turn in [-0.52, 0.52] {
                        let a = back + turn;
                        let _ = MoveToEx(dc, x2, y2, None);
                        let _ = LineTo(dc, x2 + (14.0 * a.cos()) as i32, y2 + (14.0 * a.sin()) as i32);
                    }
                }
                app::Ink::Highlight { rect } => {
                    let (x, y) = p([rect[0], rect[1]]);
                    let _ = Rectangle(dc, x, y, x + rect[2] as i32, y + rect[3] as i32);
                }
                app::Ink::Clear => {}
            }
        }
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(pen.into());
        let _ = DeleteObject(key.into());
        let _ = EndPaint(h, &ps);
    }
    LRESULT(0)
}

fn register(name: PCWSTR, proc_: WNDPROC, background: HBRUSH) -> Result<(), String> {
    // SAFETY: a class for this module's windows.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: proc_,
            hInstance: instance.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: background,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err("window class".into());
        }
    }
    Ok(())
}

fn window(
    ex: WINDOW_EX_STYLE,
    class: PCWSTR,
    title: &str,
    style: WINDOW_STYLE,
    r: [i32; 4],
    owner: Option<HWND>,
) -> Result<HWND, String> {
    // SAFETY: a top-level window of a class registered above.
    let h = unsafe {
        CreateWindowExW(
            ex,
            class,
            &wide(title),
            style,
            r[0],
            r[1],
            r[2],
            r[3],
            owner,
            None,
            None,
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    // Freefall's own windows never reach the model's frames.
    // SAFETY: our own window.
    unsafe {
        let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
    }
    Ok(h)
}

/// The app: returns the process exit code.
pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // SAFETY: a plain read. 0x0C: French, of any country.
    lang::set_french(unsafe { GetUserDefaultUILanguage() } & 0x3FF == 0x0C);
    if let [flag, dir] = args.as_slice()
        && flag.starts_with("--shots")
    {
        lang::set_french(flag == "--shots-fr");
        return match shots(std::path::Path::new(dir)) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        };
    }
    match run_inner() {
        Ok(()) => 0,
        Err(e) => {
            // SAFETY: an owner-less message box.
            unsafe { MessageBoxW(None, &wide(&tr(&e)), w!("Freefall"), MB_ICONERROR) };
            1
        }
    }
}

struct Windows {
    main: HWND,
    pill: HWND,
    overlay: HWND,
    ink: HWND,
}

fn create_windows() -> Result<Windows, String> {
    register(w!("FreefallMain"), Some(main_proc), HBRUSH::default())?;
    register(w!("FreefallPill"), Some(pill_proc), HBRUSH::default())?;
    register(w!("FreefallCompanion"), Some(overlay_proc), HBRUSH::default())?;
    register(w!("FreefallInk"), Some(ink_proc), HBRUSH::default())?;
    let main = window(
        WINDOW_EX_STYLE::default(),
        w!("FreefallMain"),
        &format!("Freefall {}", crate::BUILD),
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
        [CW_USEDEFAULT, 0, MAIN_SIZE[0], MAIN_SIZE[1]],
        None,
    )?;
    fit(main, MAIN_SIZE[0], MAIN_SIZE[1]);
    let pill = window(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallPill"),
        "Freefall",
        WS_POPUP | WS_CLIPCHILDREN,
        [0, 0, 10, 10],
        None,
    )?;
    // SAFETY: our own layered window, opaque.
    unsafe { SetLayeredWindowAttributes(pill, COLORREF(0), 255, LWA_ALPHA) }.map_err(|e| e.to_string())?;
    for (id, name) in [
        (ID_CANCEL, "Cancel"),
        (ID_ALLOW_TASK, "Allow for this task"),
        (ID_NOW, "Now"),
        (ID_TALK_SEND, "Send"),
        (ID_LIVE, "End Live"),
        (ID_MUTE, "Mute"),
        (ID_CORRECT, "Correct"),
        (ID_STOP, "Stop"),
        (ID_RESUME, "Resume"),
        (ID_KEEP, "Save"),
    ] {
        let style = BS_OWNERDRAW as u32 | WS_TABSTOP.0;
        let b = control(pill, w!("BUTTON"), name, style, Default::default(), [0; 4], id);
        // SAFETY: our own button.
        unsafe {
            let _ = ShowWindow(b, SW_HIDE);
        }
    }
    let style = (ES_AUTOHSCROLL | ES_LEFT) as u32 | WS_TABSTOP.0;
    let field = control(pill, w!("EDIT"), "", style, Default::default(), [0; 4], ID_PILL_FIELD);
    // SAFETY: our own control.
    unsafe {
        let _ = ShowWindow(field, SW_HIDE);
    }
    let overlay = window(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallCompanion"),
        "",
        WS_POPUP,
        [0, 0, 360, 32],
        None,
    )?;
    // SAFETY: our own layered window; magenta pixels are transparent.
    unsafe { SetLayeredWindowAttributes(overlay, KEY, 0, LWA_COLORKEY) }.map_err(|e| e.to_string())?;
    let ink = window(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallInk"),
        "",
        WS_POPUP,
        virtual_screen(),
        None,
    )?;
    // SAFETY: as the companion.
    unsafe { SetLayeredWindowAttributes(ink, KEY, 0, LWA_COLORKEY) }.map_err(|e| e.to_string())?;
    Ok(Windows {
        main,
        pill,
        overlay,
        ink,
    })
}

fn pump() {
    let mut msg = MSG::default();
    // SAFETY: this thread's own message queue.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// `freefall-app --shots DIR` (`--shots-fr`: in French): a picture of the window and of the pill in each
/// state, to check how they look. No brain, microphone or hot key; nothing is
/// saved but the pictures.
fn shots(dir: &std::path::Path) -> Result<(), String> {
    win::init()?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let w = create_windows()?;
    for h in [w.main, w.pill, w.overlay] {
        // SAFETY: our own windows, in these pictures only.
        unsafe { SetWindowDisplayAffinity(h, WDA_NONE) }.map_err(|e| e.to_string())?;
    }
    // The other ends stay here: what the window sends goes nowhere.
    let (worker, _rx) = mpsc::channel();
    let (_tx, from_worker) = mpsc::channel();
    let (voice, _voice) = mpsc::channel();
    let mut ui = Ui {
        main: w.main,
        overlay: w.overlay,
        ink: w.ink,
        inks: Vec::new(),
        pill_window: w.pill,
        pill: Pill::default(),
        pages: build_main(w.main, app::TALK_KEYS[0].0),
        worker: ToWorkerThread(worker),
        from_worker,
        settings: Settings::default(),
        talk_keys: Some(0),
        saved: Vec::new(),
        last_task: None,
        updating: None,
        look: "Check now",
        update: None,
        install: false,
        plan: Default::default(),
        plan_busy: false,
        plan_stdin: None,
        voice_stdin: None,
        voice_waits: false,
        voice_run: 0,
        talking: None,
        ending: None,
        live_mic: None,
        live_recorder: None,
        live_line: LiveLine::default(),
        live_since: None,
        front: None,
        voice,
        post: Arc::new(|_| {}),
        pending: None,
        allowed: Vec::new(),
        point: None,
        pointer: [0.0; 2],
    };
    let shoot = |name: &str, h: HWND, margin: i32| -> Result<(), String> {
        for _ in 0..10 {
            pump();
            std::thread::sleep(Duration::from_millis(30));
        }
        let path = dir.join(format!("{name}.bmp"));
        std::fs::write(path, look::picture(h, margin)?).map_err(|e| e.to_string())
    };
    toggle_main(w.main);
    show_page(&mut ui, false);
    set_text(w.main, ID_STATUS, "Idle. Screen goes to OpenAI only while a task runs.");
    shoot("1-home", w.main, 0)?;
    for l in [
        "> what is 245 * 18",
        "4410",
        "Done: what is 245 * 18",
        "> open youtube",
        "Stopped: command failed or denied: click (off_target_window)",
    ] {
        append_history(w.main, l);
    }
    ui.settings.drive_allowed = true;
    ui.settings.update_to = "9.9.9".into();
    ui.settings.mode = Mode::Drive;
    ui.pill.work("open youtube", "Working");
    show_pill(&mut ui);
    shoot("2-home-working", w.main, 0)?;
    ui.pill.hide();
    ui.settings.instructions = "Answer in French.\nOpen links in Firefox.".into();
    show_page(&mut ui, true);
    shoot("3-settings", w.main, 0)?;
    let plan = "signed_in=true\naccount=someone@example.com\nmodel=gpt-6-luna";
    ui.settings.plan_told = true;
    on_plan(&mut ui, "status", Ok(app::Plan::parse(plan)));
    set_field(w.main, ID_MODEL, "chatgpt-plan:gpt-6-luna");
    show_key_state(&ui, "chatgpt-plan:gpt-6-luna");
    shoot("3b-settings-chatgpt", w.main, 0)?;
    toggle_main(w.main);

    ui.pill.listen(false);
    ui.pill.on(&ToUi::MicOn);
    show_pill(&mut ui);
    shoot("4-pill-listening", w.pill, 12)?;
    ui.pill.listen(true);
    ui.pill.on(&ToUi::MicOn);
    show_pill(&mut ui);
    shoot("5-pill-listening-button", w.pill, 12)?;
    ui.pill.hide();
    ui.pill.set_live(true);
    show_pill(&mut ui);
    shoot("5b-pill-live-starts", w.pill, 12)?;
    ui.pill.on(&ToUi::Live(app::Live::Text {
        mine: true,
        text: "open YouTube and play a Celine Dion song".into(),
        done: true,
    }));
    ui.pill.on(&ToUi::Live(app::Live::Cost(0.04, None)));
    show_pill(&mut ui);
    shoot("5c-pill-live", w.pill, 12)?;
    ui.pill.mute(true, false);
    show_pill(&mut ui);
    shoot("5d-pill-live-muted", w.pill, 12)?;
    ui.pill.set_live(false);
    ui.pill.work("Open Notepad and type hello", "Thinking");
    show_pill(&mut ui);
    shoot("6-pill-working", w.pill, 12)?;
    ui.pill.on(&ToUi::Held(Some(false)));
    show_pill(&mut ui);
    shoot("6b-pill-held", w.pill, 12)?;
    ui.pill.on(&ToUi::Held(Some(true)));
    show_pill(&mut ui);
    shoot("6c-pill-held-mouse", w.pill, 12)?;
    ui.pill.on(&ToUi::Held(None));
    for (name, link) in [
        (
            "7-pill-question",
            "https://www.bing.com/search?q=weather+paris".to_string(),
        ),
        (
            "8-pill-question-long",
            format!("https://www.bing.com/search?q=weather&x={}", "long".repeat(60)),
        ),
    ] {
        show_confirm(&mut ui, format!("Open {link}"), 60.0, mpsc::channel().0);
        shoot(name, w.pill, 12)?;
        answer_confirm(&mut ui, false);
    }
    show_confirm(
        &mut ui,
        "press return (the focused element is unknown)".into(),
        15.0,
        mpsc::channel().0,
    );
    shoot("8b-pill-question-repeats", w.pill, 12)?;
    answer_confirm(&mut ui, false);
    ui.pill.on(&ToUi::Say("245 * 18 = 4410".into()));
    ui.pill.on(&ToUi::Idle);
    show_pill(&mut ui);
    shoot("9-pill-done", w.pill, 12)?;
    on_worker(&mut ui, ToUi::Finished("open youtube and play Dido".into()));
    show_pill(&mut ui);
    shoot("9b-pill-done-save", w.pill, 12)?;
    name_task(&mut ui);
    shoot("9c-pill-name", w.pill, 12)?;
    ui.pill.say("Saved. To run it, say or type: run my music");
    ui.pill
        .fail("Stopped: command failed or denied: click (off_target_window)");
    show_pill(&mut ui);
    shoot("10-pill-stopped", w.pill, 12)?;
    // On a throwaway computer only: it changes the real screen's scale.
    if std::env::var_os("FREEFALL_SHOTS_SCALE").is_some() {
        // SAFETY: the action takes a number: steps above the recommended scale.
        unsafe { SystemParametersInfoW(SYSTEM_PARAMETERS_INFO_ACTION(0x9F), 2, None, SPIF_UPDATEINIFILE) }
            .map_err(|e| e.to_string())?;
        for _ in 0..100 {
            pump();
            std::thread::sleep(Duration::from_millis(30));
        }
        show_pill(&mut ui);
        shoot("12-scaled-pill", w.pill, 12)?;
        toggle_main(w.main);
        shoot("12-scaled-settings", w.main, 0)?;
        show_page(&mut ui, false);
        shoot("12-scaled-home", w.main, 0)?;
    }
    show_point(&mut ui, Some([400.0, 300.0]), "click 400 300".into());
    UI.with(|u| *u.borrow_mut() = Some(ui)); // its paint reads the label there
    shoot("11-pointer", w.overlay, 0)
}

/// One Freefall at a time. The same build already open: show it and return
/// true. Another build (from before an update): it quits, as from its menu.
fn already_open() -> Result<bool, String> {
    // SAFETY: messages to the window of another Freefall, found by its class;
    // the process handle is closed here.
    unsafe {
        let Ok(old) = FindWindowW(w!("FreefallMain"), None) else {
            return Ok(false);
        };
        let mut title = [0u16; 128];
        let n = GetWindowTextW(old, &mut title).max(0) as usize;
        // Any program can name a window class so: only Freefall gets a message.
        let pid = win::probe::pid_of(old);
        // (An update renames the .exe of a running Freefall to an .rbf file.)
        let exe = win::probe::image_path(pid).unwrap_or_default().to_lowercase();
        if !exe.ends_with("\\freefall-app.exe") && !exe.ends_with(".rbf") {
            return Ok(false);
        }
        if String::from_utf16_lossy(&title[..n]) == format!("Freefall {}", crate::BUILD) {
            if IsWindowVisible(old).as_bool() {
                let _ = SetForegroundWindow(old);
            } else {
                // As a click on its icon.
                let _ = PostMessageW(Some(old), WM_TRAY, WPARAM(0), LPARAM(WM_LBUTTONUP as isize));
            }
            return Ok(true);
        }
        // Until it is gone its brain keeps the port. While a message box of its
        // own is open (its window is disabled) it cannot quit cleanly: not asked.
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid);
        let gone = process.is_ok_and(|p| {
            let gone = windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(old).as_bool()
                && PostMessageW(Some(old), WM_DESTROY, WPARAM(0), LPARAM(0)).is_ok()
                && WaitForSingleObject(p, 15_000) == WAIT_OBJECT_0;
            let _ = CloseHandle(p);
            gone
        });
        if gone {
            Ok(false)
        } else {
            Err(
                "An older Freefall is still open. Quit it from its icon near the clock, then start Freefall again."
                    .into(),
            )
        }
    }
}

fn run_inner() -> Result<(), String> {
    if already_open()? {
        return Ok(());
    }
    win::init()?;
    let settings = load_settings();
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        journal::start(&PathBuf::from(dir).join("Freefall").join("logs"));
    }
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |why| {
        journal::note("app", &format!("crashed: {why}"));
        usual(why);
    }));
    journal::note(
        "app",
        &format!(
            "Freefall {} started: {}, {:?}, private {}, language {}",
            crate::BUILD,
            settings.model,
            settings.mode,
            if settings.private.is_empty() { "off" } else { "on" },
            if settings.language.is_empty() {
                "auto"
            } else {
                &settings.language
            },
        ),
    );
    let Windows {
        main,
        pill,
        overlay,
        ink,
    } = create_windows()?;

    let talk_keys = take_talk_keys(main, &settings.talk_keys);
    let pages = build_main(main, talk_name(talk_keys));
    if let Some(line) = talk_taken(&settings.talk_keys, talk_keys).filter(|_| talk_keys.is_some()) {
        append_history(main, &line);
    }
    let saved = tasks_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| saved::parse(&t))
        .unwrap_or_default();
    // SAFETY: our own window; the icons live as long as the process.
    unsafe {
        SendMessageW(
            main,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(freefall_icon(32).0 as isize)),
        );
        SendMessageW(
            main,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(freefall_icon(16).0 as isize)),
        );
    }

    let (to_worker, worker_rx) = mpsc::channel();
    let (to_ui, ui_rx) = mpsc::channel::<ToUi>();
    let (main_raw, pill_raw) = (main.0 as isize, pill.0 as isize);
    let post = move |m: ToUi| {
        if let Some((who, what)) = app::logged(&m) {
            journal::note(who, &what);
        }
        if to_ui.send(m).is_ok() {
            // SAFETY: posting to our own window (any thread may post).
            unsafe {
                let _ = PostMessageW(Some(HWND(main_raw as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    };
    let worker_settings = settings.clone();
    let live_line = LiveLine::default();
    let worker_line = live_line.clone();
    let poster: Arc<dyn Fn(ToUi) + Send + Sync> = Arc::new(post.clone());
    let (voice_tx, voice_rx) = mpsc::channel();
    std::thread::spawn(move || speaker(voice_rx));
    let worker_thread = std::thread::spawn(move || worker(worker_rx, post, worker_settings, pill_raw, worker_line));
    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            main,
            overlay,
            ink,
            inks: Vec::new(),
            pill_window: pill,
            pill: Pill::default(),
            pages,
            worker: ToWorkerThread(to_worker),
            from_worker: ui_rx,
            settings,
            talk_keys,
            saved,
            last_task: None,
            updating: None,
            look: "Check now",
            update: None,
            install: false,
            plan: Default::default(),
            plan_busy: false,
            plan_stdin: None,
            voice_stdin: None,
            voice_waits: false,
            voice_run: 0,
            talking: None,
            ending: None,
            live_mic: None,
            live_recorder: None,
            live_line,
            live_since: None,
            front: None,
            voice: voice_tx,
            post: poster,
            pending: None,
            allowed: Vec::new(),
            point: None,
            pointer: [0.0; 2],
        })
    });
    with_ui(|ui| {
        let audience = ui.settings.provider();
        let idle = format!("Idle. Screen goes to {audience} only while a task runs.");
        set_text(ui.main, ID_STATUS, &idle);
        show_page(ui, false);
        if ui.settings.update_check {
            run_update(ui, false); // at each start: one may have come out since
        }
        // SAFETY: a timer on our own window, each hour.
        unsafe { SetTimer(Some(ui.main), TIMER_UPDATE, 3_600_000, None) };
    });
    // SAFETY: an out-of-context hook, called on this thread by its message loop.
    let foreground = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    // SAFETY: our icon on our window; the message loop owns the thread.
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: main,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: freefall_icon(GetSystemMetrics(SM_CXSMICON)),
            ..Default::default()
        };
        let tip: Vec<u16> = "Freefall".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        toggle_main(main);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if IsDialogMessageW(main, &msg).as_bool() || IsDialogMessageW(pill, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // SAFETY: the hook set above (a null one is refused harmlessly).
    let _ = unsafe { UnhookWinEvent(foreground) };
    // Again after WM_DESTROY: it finds `Ui` in use when Quit comes under a menu
    // or message box of ours, and the join below would then never end.
    let mut install = None;
    with_ui(|ui| {
        install = ui.update.take().filter(|_| ui.install);
        live_ended(ui, None);
        let _ = ui.worker.send(ToWorker::Quit);
        answer_confirm(ui, false);
        ui.plan_stdin = None;
    });
    // The worker must not wait for this thread to change the pill's style.
    // SAFETY: our own window.
    let _ = unsafe { DestroyWindow(pill) };
    // Quit was sent on WM_DESTROY: wait for the worker to stop the brain it started.
    let _ = worker_thread.join();
    journal::note("app", "closed");
    if let Some(Err(e)) = install.map(|u| win::update::install(&u)) {
        message_box(HWND::default(), &format!("Error: Update: {e}"), MB_ICONERROR);
    }
    Ok(())
}
