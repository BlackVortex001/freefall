//! One client session with the brain: send frames and element tables, run the
//! brain's commands through the mode gate, answer confirmations and queries.
//!
//! Defaults are the safe ones: dry-run mode (plan, post nothing), full-screen
//! capture unless the user picks Private mode, confirmations denied by a
//! client without UI, Esc twice stops everything.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::backend::{self, AxAction, Backends, Command, Field, FocusRead, Secret};
use crate::lines::{self, Button, Line};
use crate::media::{self, MediaKind};
use crate::open::{self, OpenTarget};
use crate::owner;
use crate::plan::{self, Mapping};
use crate::privacy::{self, CaptureScope, FrameGuard, TargetBinding};
use crate::protocol::brain::AxFocus;
use crate::protocol::*;
use crate::safety::{self, ConfirmPolicy, Decision, InputArbiter, UserEvent, UserEventKind};
use crate::transport::{AudioLine, Incoming, Transport, WsTransport, audio_frame};

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// `client` in session.create, e.g. "freefall-windows/0.2".
    pub client_name: String,
    pub mode: Mode,
    pub scope: CaptureScope,
    pub drive_consent: bool,
    pub confirm: ConfirmPolicy,
    /// `platform` in session.create (macos, windows, linux): the brain plans
    /// ctrl shortcuts on Windows and Linux. From the client name by default.
    pub platform: Option<String>,
    /// The token the launcher started the brain with. Set: `start` sends
    /// the owner proof and fails unless the brain proves the same token, so
    /// nothing is captured for a program that only holds the port.
    pub owner_token: Option<String>,
    /// This client runs `open` (Start menu apps, links after the person
    /// agrees) in Drive: session.create says so (capability `open`).
    pub open: bool,
    /// The user's input holds the running task instead of ending it, and
    /// `resume` or the next request goes on (capability `steer`).
    pub steer: bool,
}

impl ClientConfig {
    pub fn new(client_name: &str) -> Self {
        ClientConfig {
            client_name: client_name.to_string(),
            mode: Mode::DryRun,
            scope: CaptureScope::FullScreen { display: 1 },
            drive_consent: false,
            confirm: ConfirmPolicy::Deny,
            platform: platform_of(client_name).map(str::to_string),
            owner_token: None,
            open: false,
            steer: false,
        }
    }
}

/// The brain counts a focus report only 1.2 s after the command that moved
/// focus (its FOCUS_REPORT_LAG_S): read a little later than that.
const FOCUS_REPORT_AFTER: Duration = Duration::from_millis(1300);

/// `start` with an owner token, when the brain did not prove it holds it.
pub const NOT_OURS: &str = "brain not verified: the program at the brain's address did not prove it is the brain \
     this launch started, so nothing was sent. Another program may hold the port; close Freefall and start it again";

/// The brain's close reason when it serves only the app that started it
/// (in the brain's server/__init__.py).
const OWNER_ONLY_REASON: &str = "serves only the app that started it";

/// Said instead of a bare close when another Freefall's brain holds the port.
pub const ANOTHER_FREEFALL: &str = "another Freefall is running, and its brain serves only the Freefall that started it, \
     so this run sent nothing. Close that Freefall first (on Windows, the \"Freefall brain\" window on the taskbar), \
     then start Freefall again";

fn closed(reason: Option<String>) -> String {
    match reason {
        Some(r) => format!("brain closed the session: {r}"),
        None => "brain closed the session".into(),
    }
}

/// A session refused because another Freefall started the brain gets the
/// plain words; any other error stays as it is.
fn another_freefall(error: String) -> String {
    if error.contains(OWNER_ONLY_REASON) {
        ANOTHER_FREEFALL.into()
    } else {
        error
    }
}

/// Drains the user's input since the last call (the OS monitor).
pub type UserMonitor = Box<dyn FnMut() -> Vec<UserEvent>>;
/// Asks the person to approve one action (`ConfirmPolicy::Ask`); blocks until
/// they answer or the countdown runs out, and returns whether they approved.
/// None: they want to say something first (`steer`), so the task is held.
pub type ConfirmAsker = Box<dyn FnMut(&ConfirmRequest) -> Option<bool>>;
/// Sees each command just before it runs, with the global point (physical
/// pixels) where its pointer goes, if it has one, and its frame's mapping, so
/// a UI can show where it acts or draw what Guide mode points at.
pub type CommandObserver = Box<dyn FnMut(&WireCommand, Option<[f64; 2]>, Option<Mapping>)>;

/// A task the user holds (`steer`). The brain's labels are the authority:
/// "On hold" confirms it and the "Thinking" after it ends it.
#[derive(Debug, Clone, Copy)]
struct Hold {
    /// "On hold" labels still to come: one for each hold sent.
    unconfirmed: u32,
    /// Asked to go on: input from now on is a new takeover.
    resuming: bool,
    /// Only mouse moves so far: it goes on by itself once the mouse rests.
    moves_only: bool,
    last_input: Instant,
    /// The brain began it, while the person speaks in Live.
    by_brain: bool,
}

/// The mouse rests this long before a task held by its movement goes on.
const REST: Duration = Duration::from_secs(2);
/// Time for a typed Tab to move the focus.
const FOCUS_SETTLE: Duration = Duration::from_millis(60);

/// Keys that put text in a field: a character, or a paste. Shortcuts, Tab,
/// arrows, Escape and Return do not. A modifier counts only before the
/// character: after it, the character is already typed.
fn enters_text(line: &Line) -> bool {
    let character = |k: &String| k == "space" || k.chars().count() == 1;
    match line {
        Line::Hold { key } => character(key) || key == "insert",
        Line::Press { keys } => {
            let paste = keys.iter().any(|k| k == "v" || k == "insert");
            let first = keys.iter().position(character);
            // Alt (AltGr, Option) with a character can type one: not in this list.
            let is = |k: &String, names: &[&str]| names.contains(&k.strip_prefix("right").unwrap_or(k));
            let shortcut = |k: &String| is(k, &["cmd", "win", "control", "ctrl"]);
            let alt = keys.iter().any(|k| is(k, &["option", "alt"]));
            paste || first.is_some_and(|i| alt || !keys[..i].iter().any(shortcut))
        }
        _ => false,
    }
}
/// Whether a line opens the context menu of what has focus.
fn menu_key(line: &Line) -> bool {
    let Line::Press { keys } = line else { return false };
    let has = |names: &[&str]| keys.iter().any(|k| names.contains(&k.as_str()));
    has(&["apps", "menu", "contextmenu"]) || (has(&["f10"]) && has(&["shift", "rightshift"]))
}
const BY_HAND: &str = "press escape, click in the field and press ctrl+v, or ask the person to paste it";
const TAKEN_BACK: &str = "bad_command: interrupted by the user";
/// Not "interrupted": the person did not take over, the brain settles what follows.
const SUSPENDED: &str = "suspended: the person started to speak, or the task is on hold";

/// Characters typed between two looks at the person: about 0.3 s on Windows.
const TYPE_CHUNK: usize = 20;

const KEEP_FRAMES: usize = 16;
const KEEP_TABLES: usize = 8;

const POINTER_REFUSAL_HINT: &str =
    "Background pointer input refused. Check that the requested point is inside the target window and unobstructed.";
const KEYBOARD_REFUSAL_HINT: &str = "Background keyboard/text input refused. Check that the target window is still open and the intended field is selected.";

struct InputRefusal {
    cmd_id: String,
    hint: &'static str,
}

/// Only attribute refusals when the plan identifies exactly one input family.
fn refusal_hint(events: &[plan::PlannedEvent]) -> Option<&'static str> {
    let (mut pointer, mut keys) = (false, false);
    for e in events {
        match e {
            plan::PlannedEvent::MouseMove { .. }
            | plan::PlannedEvent::MouseDown { .. }
            | plan::PlannedEvent::MouseUp { .. }
            | plan::PlannedEvent::Scroll { .. } => pointer = true,
            plan::PlannedEvent::KeyDown { .. }
            | plan::PlannedEvent::KeyUp { .. }
            | plan::PlannedEvent::Unicode { .. } => keys = true,
            plan::PlannedEvent::Sleep { .. } => {}
        }
    }
    match (pointer, keys) {
        (true, false) => Some(POINTER_REFUSAL_HINT),
        (false, true) => Some(KEYBOARD_REFUSAL_HINT),
        _ => None,
    }
}

pub struct Client<T: Transport> {
    pub cfg: ClientConfig,
    t: T,
    b: Backends,
    started: Instant,
    ids: u64,
    pub session: Option<String>,
    seq: u32,
    frames: VecDeque<(u32, Mapping)>,
    guard: FrameGuard,
    tables: VecDeque<(String, Vec<AxElement>)>,
    last_table: Option<(Vec<AxElement>, [u32; 2])>,
    table_serial: u32,
    arbiter: InputArbiter,
    /// Commands not finished yet, the running one first.
    queue: VecDeque<WireCommand>,
    /// Brain messages read while a line ran, for `pump` to handle in order.
    early: VecDeque<Incoming>,
    /// When the `wait` at the front of the queue is over.
    wake: Option<Instant>,
    /// The last yes: for which command, where, and whether it types there.
    yes: Option<(String, Field, bool)>,
    /// The agent opened a context menu: the field its Paste goes to.
    behind: Option<Field>,
    /// Results not sent yet.
    finished: Vec<CommandResult>,
    stopped: bool,
    /// What the user did to take over, until `take_takeover` reads it.
    takeover: Option<UserEventKind>,
    hold: Option<Hold>,
    /// The OS user-input monitor (low-level hooks on Windows), polled between
    /// brain messages and before every command, so takeover and Esc twice
    /// fire while a batch runs.
    monitor: Option<UserMonitor>,
    /// When to read the focused field next, and the last command by then.
    focus_due: Option<(Instant, Option<String>)>,
    focus_read: Option<(FocusRead, Option<String>)>,
    /// The last report named a text field.
    field_reported: bool,
    asker: Option<ConfirmAsker>,
    observer: Option<CommandObserver>,
    audio_seq: Arc<AtomicU32>,
    /// Live voice's own way in, while it is open.
    line: Option<AudioLine>,
    /// Local-only notes (never sent to the brain or a model).
    pub log: Vec<String>,
    /// Local hints for the terminal. Drained after each pump.
    pub(crate) ink_hints: Vec<String>,
    pub said: Vec<String>,
    pub labels: Vec<String>,
    pub results: Vec<CommandResult>,
    /// Local Windows diagnostics, kept separate from the session log and wire results.
    refusals: Vec<InputRefusal>,
}

impl Client<WsTransport> {
    /// The way in for microphone sound that does not wait for this session's
    /// thread. Only for Live voice, while it is on: `live_stop` closes it.
    pub fn audio_line(&mut self) -> AudioLine {
        let line = self.t.audio_line(self.started, self.audio_seq.clone());
        if let Some(old) = self.line.replace(line.clone()) {
            old.close();
        }
        line
    }
}

impl<T: Transport> Client<T> {
    pub fn new(cfg: ClientConfig, t: T, b: Backends) -> Self {
        let guard = FrameGuard::new(&cfg.scope);
        Client {
            cfg,
            t,
            b,
            started: Instant::now(),
            ids: 0,
            session: None,
            seq: 0,
            frames: VecDeque::new(),
            guard,
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            arbiter: InputArbiter::new(),
            queue: VecDeque::new(),
            early: VecDeque::new(),
            wake: None,
            yes: None,
            behind: None,
            finished: Vec::new(),
            stopped: false,
            takeover: None,
            hold: None,
            monitor: None,
            focus_due: Some((Instant::now(), None)),
            focus_read: None,
            field_reported: false,
            asker: None,
            observer: None,
            audio_seq: Arc::default(),
            line: None,
            log: Vec::new(),
            ink_hints: Vec::new(),
            said: Vec::new(),
            labels: Vec::new(),
            results: Vec::new(),
            refusals: Vec::new(),
        }
    }

    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// The user input that interrupted the task, once: the brain only says "stopped".
    pub fn take_takeover(&mut self) -> Option<UserEventKind> {
        self.takeover.take()
    }

    fn send(&mut self, kind: &str, data: &impl Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session.as_deref(), self.now(), self.ids, data);
        self.t.send_text(text)
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.cfg.scope.binding()
    }

    /// Send `session.create` and wait for `session.created`.
    pub fn start(&mut self, timeout: Duration) -> Result<SessionCreated, String> {
        let mut modes = vec![Mode::DryRun];
        if self.cfg.mode != Mode::DryRun {
            modes.push(self.cfg.mode);
        }
        let target_app = match &self.cfg.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut capabilities = vec![CAPABILITIES[0].to_string()];
        if target_app.is_some() {
            capabilities.push(CAPABILITIES[1].to_string()); // element tables need a bound target
        }
        if self.cfg.open {
            capabilities.push(CAP_OPEN.to_string());
        }
        if self.cfg.steer {
            capabilities.push(CAP_STEER.to_string());
        }
        // The brain uses the first display until the frame metadata arrives.
        let mut displays = self.b.capture.displays();
        if self.cfg.platform.as_deref() == Some("windows")
            && let CaptureScope::Private { display, .. } = self.cfg.scope
            && let Some(index) = displays.iter().position(|d| d.id == display)
        {
            displays[..=index].rotate_right(1);
        }
        let mut create = SessionCreate {
            client: self.cfg.client_name.clone(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.b.input.name().into()
            },
            target_app,
            capabilities,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            confirmations: (self.cfg.confirm == ConfirmPolicy::Ask).then_some(true),
            platform: self.cfg.platform.clone(),
            owner_nonce: None,
            owner_proof: None,
        };
        let mut expected = None;
        if let Some(token) = &self.cfg.owner_token {
            let nonce = owner::random_hex()?;
            create.owner_proof = Some(owner::proof(token, owner::Role::App, &nonce));
            expected = Some(owner::proof(token, owner::Role::Brain, &nonce));
            create.owner_nonce = Some(nonce);
        }
        self.send(ev::SESSION_CREATE, &create)?;
        let deadline = Instant::now() + timeout;
        let Some(expected) = expected else {
            while Instant::now() < deadline {
                let event = self.pump(deadline - Instant::now()).map_err(another_freefall)?;
                if let Some(BrainEvent::SessionCreated(c)) = event {
                    return Ok(c);
                }
            }
            return Err("no session.created from the brain".into());
        };
        // Until the brain proves the token, nothing it sends is acted on:
        // only session.created is read and every other event is dropped (no
        // command runs, no element table or confirmation reply goes out), as
        // in the Mac app. A brain started with a token closes a session that
        // does not prove it; one that does not answer is no more ours.
        while Instant::now() < deadline {
            let text = match self.t.recv(deadline - Instant::now()) {
                Ok(None) | Ok(Some(Incoming::Binary(_))) => continue,
                Ok(Some(Incoming::Text(t))) => t,
                Ok(Some(Incoming::Closed)) => {
                    let why = closed(self.t.close_reason());
                    return Err(another_freefall(format!("{NOT_OURS} ({why})")));
                }
                Err(e) => return Err(format!("{NOT_OURS} ({e})")),
            };
            let Ok(BrainEvent::SessionCreated(c)) = BrainEvent::parse(&text) else {
                continue;
            };
            if !c.owner_proof.as_deref().is_some_and(|p| owner::matches(p, &expected)) {
                return Err(NOT_OURS.into());
            }
            self.handle(&BrainEvent::SessionCreated(c.clone()))?;
            return Ok(c);
        }
        Err(format!("{NOT_OURS} (no session.created from the brain)"))
    }

    /// A new task, or with `steer` a correction of the running one, which
    /// then goes on.
    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.going_on();
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": text }))
    }

    /// The user's standing instructions for every task of this session.
    pub fn set_instructions(&mut self, text: &str) -> Result<(), String> {
        self.send(ev::INSTRUCTIONS_SET, &json!({ "text": text }))
    }

    /// Is the running task held, and does only mouse movement hold it?
    pub fn held(&self) -> Option<bool> {
        self.hold.map(|h| h.moves_only)
    }

    /// Hold the running task (`steer`): nothing more runs until `resume` or
    /// the next request. The brain ignores it when no task runs.
    pub fn pause(&mut self, moves_only: bool) -> Result<(), String> {
        match self.hold.as_mut() {
            Some(h) => {
                h.last_input = Instant::now();
                if h.by_brain && moves_only && !h.resuming {
                    return Ok(()); // nothing runs, and what they say decides
                }
                h.moves_only &= moves_only;
                if !(std::mem::take(&mut h.resuming) | std::mem::take(&mut h.by_brain)) {
                    return Ok(());
                }
                h.unconfirmed += 1; // the labels of the last hold and resume may still come
            }
            None => {
                self.hold = Some(Hold {
                    unconfirmed: 1,
                    resuming: false,
                    moves_only,
                    last_input: Instant::now(),
                    by_brain: false,
                });
            }
        }
        self.take_back(NackScope::UserInput)
    }

    pub fn resume(&mut self) -> Result<(), String> {
        if self.hold.is_none() {
            return Ok(());
        }
        self.poll_user()?; // the click on Resume itself is not a new takeover
        self.going_on();
        self.send(ev::TASK_RESUME, &json!({}))
    }

    /// Goes on once the mouse that alone held the task has rested.
    pub fn resume_when_still(&mut self) -> Result<(), String> {
        match self.hold {
            Some(h) if h.unconfirmed == 0 && h.moves_only && !h.resuming && h.last_input.elapsed() >= REST => {
                self.resume()
            }
            _ => Ok(()),
        }
    }

    fn going_on(&mut self) {
        if let Some(h) = self.hold.as_mut() {
            h.resuming = true;
        }
    }

    /// Ask the person; None from them holds the task and counts as no.
    fn ask(&mut self, r: &ConfirmRequest) -> Result<bool, String> {
        let answer = self.asker.as_mut().map_or(Some(false), |ask| ask(r));
        if answer.is_none() {
            self.pause(false)?;
        }
        Ok(answer.unwrap_or(false))
    }

    /// Capture and send one frame if the scope allows it, then the target's
    /// element table (Private mode). Returns whether a frame was sent.
    pub fn capture_once(&mut self) -> Result<bool, String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(false);
        }
        // Live layout first (#748): bounds, windows and input must agree
        // with the OS right now, not with startup coordinates.
        self.b.capture.refresh();
        let display = self.cfg.scope.display();
        let bounds = self.b.capture.display_bounds(display).ok_or("unknown display")?;
        let windows = self.b.capture.windows();
        let plan = match privacy::plan_capture(&self.cfg.scope, bounds, &windows) {
            Ok(p) => p,
            Err(why) => {
                self.log.push(format!("no frame: {why:?}"));
                return Ok(false);
            }
        };
        // Commands run in this same loop, so every input acknowledged so far
        // was posted before this instant and none during the grab.
        let captured = self.now();
        let frame = self.b.capture.grab(display, &plan)?;
        if !self.guard.allow(frame.owner, self.b.probe.as_ref()) {
            self.log
                .push(format!("capture stopped: {}", self.guard.tripped().unwrap_or("guard")));
            return Ok(false);
        }
        self.seq += 1;
        let seq = self.seq;
        let size = [frame.width, frame.height];
        self.t
            .send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        let private = plan.keep.is_some();
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display,
            scale: frame.width as f64 / plan.region[2],
            changed_rect: None,
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send(ev::FRAME_META, &meta)?;
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        while self.frames.len() > KEEP_FRAMES {
            self.frames.pop_front();
        }
        if let Some(target) = self.binding() {
            self.send_table(target, seq, plan.region, size)?;
        }
        Ok(true)
    }

    fn send_table(&mut self, target: TargetBinding, seq: u32, region: [f64; 4], size: [u32; 2]) -> Result<(), String> {
        let tree = self.b.ax.tree(target, region, size)?;
        let (elements, truncated) = privacy::element_table(&tree, target, size);
        if self.last_table.as_ref() == Some(&(elements.clone(), size))
            && let Some((table, _)) = self.tables.back()
        {
            let table = table.clone();
            return self.send(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: None,
                    truncated: None,
                    unchanged: Some(true),
                },
            );
        }
        self.table_serial += 1;
        let table = format!("t{}", self.table_serial);
        self.tables.push_back((table.clone(), elements.clone()));
        while self.tables.len() > KEEP_TABLES {
            self.tables.pop_front();
        }
        self.last_table = Some((elements.clone(), size));
        self.send(
            ev::AX_ELEMENTS,
            &AxElements {
                table,
                frame_seq: seq,
                frame: size,
                elements: Some(elements),
                truncated: truncated.then_some(true),
                unchanged: None,
            },
        )
    }

    /// Receive and handle at most one message, and carry on after a `wait`
    /// that is over. Returns early when a `wait` ends before `timeout`.
    pub fn pump(&mut self, timeout: Duration) -> Result<Option<BrainEvent>, String> {
        let left = |t: Instant| t.saturating_duration_since(Instant::now());
        let timeout = self.wake.map_or(timeout, |t| timeout.min(left(t)));
        let next = match self.early.pop_front() {
            Some(m) => Some(m),
            None => self.t.recv(timeout)?,
        };
        let text = match next {
            // Only when nothing has arrived: a stop already sent comes first.
            None => {
                self.run_queue()?;
                return self.report_focus().map(|_| None);
            }
            Some(Incoming::Binary(_)) => return Ok(None), // agent voice: not in this skeleton
            Some(Incoming::Closed) => return Err(closed(self.t.close_reason())),
            Some(Incoming::Text(t)) => t,
        };
        let event = BrainEvent::parse(&text)?;
        self.handle(&event)?;
        Ok(Some(event))
    }

    fn handle(&mut self, event: &BrainEvent) -> Result<(), String> {
        match event {
            BrainEvent::SessionCreated(c) => self.session = Some(c.session.clone()),
            BrainEvent::Label(l) => {
                if matches!(l.label.as_str(), "Paused" | "Listening") {
                    // The task ended. As on macOS, what is left never runs and
                    // nothing stays held; the brain forgets its holds here too.
                    self.queue.clear();
                    self.wake = None;
                    self.release_input();
                    self.hold = None;
                    self.behind = None;
                }
                match (l.label.as_str(), self.hold.as_mut()) {
                    (LABEL_ON_HOLD, Some(h)) => h.unconfirmed = h.unconfirmed.saturating_sub(1),
                    // The brain holds it: the person speaks in Live.
                    (LABEL_ON_HOLD, None) if self.cfg.steer => {
                        self.release_input(); // the brain counts nothing as held from here on
                        self.hold = Some(Hold {
                            unconfirmed: 0,
                            resuming: false,
                            moves_only: false,
                            last_input: Instant::now(),
                            by_brain: true,
                        });
                    }
                    ("Thinking", Some(h)) if h.unconfirmed == 0 => self.hold = None,
                    _ => {}
                }
                self.labels.push(l.label.clone());
            }
            BrainEvent::Say(s) => self.said.push(s.text.clone()),
            BrainEvent::Error(e) => self.log.push(format!("brain error {}: {}", e.code, e.message)),
            BrainEvent::Commands(c) => {
                self.queue.extend(c.cmds.iter().cloned());
                self.run_queue()?;
            }
            BrainEvent::ConfirmRequest(r) => {
                // A yes is for what was in front when it was asked. Only the
                // person moves it meanwhile: no command runs here.
                let target = self.binding();
                let looks = self.cfg.confirm == ConfirmPolicy::Ask && !self.cfg.mode.posts_nothing();
                let keys = ["type ", "press ", "hold "].iter().any(|k| r.summary.starts_with(k));
                let asked_at = looks.then(|| self.field(target));
                let mut approved = !self.stopped
                    && self.hold.is_none()
                    && match self.cfg.confirm {
                        ConfirmPolicy::Approve => true,
                        ConfirmPolicy::Ask => self.ask(r)?,
                        ConfirmPolicy::Deny => false,
                    };
                // Esc twice or a takeover while the person was deciding: no.
                if approved && (self.poll_user()? != Decision::Ignore || self.stopped) {
                    approved = false;
                }
                if approved && let Some(at) = asked_at {
                    if self.moved(&at, keys, target) {
                        self.log.push("the focus moved while the person was asked".into());
                        approved = false;
                    }
                    self.yes = r.cmd_id.clone().map(|id| (id, at, keys));
                }
                self.log.push(format!("confirm {:?}: {}", approved, r.summary));
                self.send(
                    ev::CONFIRM_REPLY,
                    &ConfirmReply {
                        confirm_id: r.confirm_id.clone(),
                        approved,
                    },
                )?;
            }
            BrainEvent::AxQuery(q) => {
                // Only the bound target's elements; without one, nothing (no other app is read).
                let (elements, frame) = match (self.binding(), self.frames.back().map(|(_, m)| *m)) {
                    (Some(target), Some(m)) => {
                        let tree = self.b.ax.tree(target, m.region, m.frame)?;
                        (privacy::element_table(&tree, target, m.frame).0, Some(m.frame))
                    }
                    _ => (Vec::new(), None),
                };
                let app = match &self.cfg.scope {
                    CaptureScope::Private { name, .. } => Some(name.clone()),
                    CaptureScope::FullScreen { .. } => None,
                };
                self.send(
                    ev::AX_RESULT,
                    &AxResult {
                        query_id: q.query_id.clone(),
                        app,
                        elements,
                        frame,
                    },
                )?;
            }
            // Also what waits here for the end of a `wait`.
            BrainEvent::LiveActivity(a) if a.active && a.who == brain::Speaker::User => {
                self.suspend_queue();
                self.send_results()?;
            }
            BrainEvent::TaskUpdated(_)
            | BrainEvent::LiveActivity(_)
            | BrainEvent::LiveState(_)
            | BrainEvent::LiveTranscript(_)
            | BrainEvent::LiveUsage(_)
            | BrainEvent::LiveMuted(_)
            | BrainEvent::Other(_) => {}
        }
        Ok(())
    }

    /// Run queued commands up to a `wait` that is not over, and send their
    /// results. It never sleeps: frames, queries and stop go on meanwhile.
    fn run_queue(&mut self) -> Result<(), String> {
        while !self.queue.is_empty() {
            // The user moves first: a takeover or Esc twice since the last
            // command NACKs the rest, which then never run.
            if self.poll_user()? != Decision::Ignore {
                break;
            }
            if self.spoken_over()? {
                self.suspend_queue();
            }
            let Some(c) = self.queue.front().cloned() else { break };
            if let Ok(Line::Wait { ms }) = lines::parse(&c.line)
                && !self.stopped
            {
                let now = Instant::now();
                if now < *self.wake.get_or_insert(now + Duration::from_millis(ms)) {
                    break;
                }
                self.wake = None;
            }
            if self.hold.is_none() && self.observer.is_some() {
                let (point, mapping) = (self.screen_point(&c), self.mapping_for(&c));
                if let Some(observe) = self.observer.as_mut() {
                    observe(&c, point, mapping);
                }
            }
            let result = if self.hold.is_some() {
                self.taken_back(c.cmd_id.clone()) // sent before the brain knew
            } else {
                self.execute(&c)
            };
            let interrupted = result.error.as_ref().is_some_and(|e| e.starts_with("interrupted"));
            // A stop while it ran (Esc twice during a question) already
            // answered for it and emptied the queue: answer once.
            if self.queue.front().is_some_and(|f| f.cmd_id == c.cmd_id) {
                if !matches!(lines::parse(&c.line), Ok(Line::Wait { .. })) {
                    self.focus_due = Some((Instant::now() + FOCUS_REPORT_AFTER, Some(c.cmd_id.clone())));
                }
                self.finished.push(result);
                self.queue.pop_front();
            }
            if interrupted && self.cfg.steer {
                self.pause(false)?; // the user typed or clicked into a line being typed
            }
        }
        self.send_results()
    }

    /// Whether the brain said, since the last look, that the person speaks or
    /// that the task holds or ended. Only looks: `pump` handles it in turn.
    fn spoken_over(&mut self) -> Result<bool, String> {
        while let Some(m) = self.t.recv(Duration::ZERO)? {
            let closed = matches!(m, Incoming::Closed);
            self.early.push_back(m);
            if closed {
                break; // every later read says the same
            }
        }
        Ok(self.early.iter().any(|m| match m {
            Incoming::Closed => true,
            Incoming::Binary(_) => false,
            Incoming::Text(t) => match BrainEvent::parse(t) {
                Ok(BrainEvent::LiveActivity(a)) => a.active && a.who == brain::Speaker::User,
                Ok(BrainEvent::Label(l)) => matches!(l.label.as_str(), "Paused" | "Listening" | LABEL_ON_HOLD),
                _ => false,
            },
        }))
    }

    /// Answer for every line that did not run, except the ones that let go.
    fn suspend_queue(&mut self) {
        let releases = |c: &WireCommand| matches!(lines::parse(&c.line), Ok(Line::Release { .. }));
        let (kept, dropped): (VecDeque<_>, VecDeque<_>) = self.queue.drain(..).partition(releases);
        self.queue = kept;
        self.wake = None;
        for c in dropped {
            let error = Some(format!("{SUSPENDED}, so this did not run"));
            self.finished.push(CommandResult {
                error,
                ..self.taken_back(c.cmd_id)
            });
        }
    }

    /// Type one part of a line, a few characters at a time: the person can
    /// speak, move or change window during a long one, and nothing typed
    /// after that would be what they want.
    fn type_part(
        &mut self,
        c: &WireCommand,
        part: &str,
        mapping: &Mapping,
        field: &Field,
        typed: &mut usize,
        total: usize,
    ) -> Result<Value, String> {
        let target = self.binding();
        let chars: Vec<char> = part.chars().collect();
        let mut done = Ok(json!({ "via": "noop" }));
        for (i, chunk) in chars.chunks(TYPE_CHUNK).enumerate() {
            if i > 0 {
                let so_far = format!("{typed} of {total} characters were typed");
                if self.poll_user()? != Decision::Ignore || self.stopped {
                    return Err(TAKEN_BACK.into()); // already answered for
                }
                if self.spoken_over()? {
                    return Err(format!("{SUSPENDED}; {so_far}"));
                }
                let now = self.field(target);
                // Ordinary fields can change identity as they fill (a cell, an
                // address bar); a yes for a password covers that field only.
                let secret = now.secret != Secret::No || field.secret != Secret::No;
                if now.window != field.window || (secret && now != *field) {
                    return Err(format!("bad_command: the focus moved while typing; {so_far}"));
                }
            }
            let line = Line::Type {
                text: chunk.iter().collect(),
            };
            done = Ok(self.post(c, &plan::plan(&line, mapping)?, target)?);
            *typed += chunk.len();
        }
        done
    }

    /// Tell the brain that a text field has focus, once per command and only
    /// after focus had time to move: a phrase meant for it then need not ask
    /// the person. Never its name: app text, and a page can name its chat box
    /// like an address bar, where Return does not ask. Not in Private mode,
    /// where a report must also say whether the target is in front, and not
    /// while a key is held: the brain would count it as let go.
    fn report_focus(&mut self) -> Result<(), String> {
        if self.cfg.mode != Mode::Drive || self.session.is_none() || self.binding().is_some() {
            return Ok(());
        }
        if self.focus_read.is_none() && self.focus_due.as_ref().is_some_and(|(at, _)| Instant::now() >= *at) {
            let after = self.focus_due.take().and_then(|(_, after)| after);
            self.focus_read = self.b.input.read_focus().map(|read| (read, after));
        }
        let role = match self.focus_read.as_ref().map(|(read, _)| read.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return Ok(()),
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Ok(role)) => role,
        };
        let after_cmd = self.focus_read.take().and_then(|(_, after)| after);
        if self.focus_due.is_some() || !self.b.input.held().is_empty() {
            return Ok(()); // a later command ran meanwhile: its own report follows
        }
        self.field_reported = role.is_some();
        let state = ClientState {
            held: Vec::new(),
            frontmost_app: None,
            pointer: self.b.input.pointer(),
            drive_consent: Some(self.cfg.drive_consent),
            ax_focus: role.map(|role| AxFocus {
                role,
                title: String::new(),
                context: None,
                after_cmd,
            }),
        };
        self.send(ev::CLIENT_STATE, &state)
    }

    /// Whether a one-line text field has focus, as far as the system says.
    fn one_line_field(&mut self) -> bool {
        self.b.input.read_focus().is_some_and(|read| {
            let role = read.recv_timeout(Duration::from_millis(500));
            role.is_ok_and(|r| r.as_deref() == Some("field"))
        })
    }

    /// The brain may have let a space through because of the last report. When
    /// focus has left that field since (the person, or the page), the space
    /// could press a button: look again right before.
    fn still_in_field(&mut self, line: &Line) -> bool {
        let presses = match line {
            Line::Type { text } => text.contains(char::is_whitespace),
            Line::Press { keys } => keys.iter().any(|k| k == "space"),
            _ => false,
        };
        !presses
            || !self.field_reported
            || self.b.input.read_focus().is_none_or(|read| {
                let role = read.recv_timeout(Duration::from_millis(500));
                role.is_ok_and(|r| r.is_some())
            })
    }

    /// What has keyboard focus. An app that is busy may not answer at once:
    /// looked at again, briefly, before that counts as unknown.
    fn field(&mut self, target: Option<TargetBinding>) -> Field {
        let mut field = self.b.input.field(self.cfg.mode, target);
        for _ in 0..2 {
            if field.secret != Secret::Unknown {
                break;
            }
            std::thread::sleep(FOCUS_SETTLE);
            field = self.b.input.field(self.cfg.mode, target);
        }
        field
    }

    /// Whether a yes given at `at` no longer holds: another window, or for
    /// keys another field, or one nobody can tell is the same.
    fn moved(&mut self, at: &Field, keys: bool, target: Option<TargetBinding>) -> bool {
        let now = self.field(target);
        let unsure = now != Field::default() && (now.secret == Secret::Unknown || now.id.is_empty());
        now.window != at.window || (keys && (unsure || now != *at))
    }

    /// Whether text may go to `field`, which has focus now. A password field
    /// asks, and that yes is for that field only: looked at again right before.
    fn may_type(&mut self, field: &Field, target: Option<TargetBinding>) -> Result<(), String> {
        match field.secret {
            Secret::No => return Ok(()),
            Secret::Unknown => {
                return Err(
                    "bad_command: cannot tell whether this is a password field, so nothing was typed; \
                            look at the screen and try once more, or ask the person to type it"
                        .into(),
                );
            }
            Secret::Yes => {}
        }
        if !self.agreed("type-password", "Type in a password field".into())? {
            return Err("bad_command: the person did not agree to type in a password field".into());
        }
        if self.moved(field, true, target) {
            return Err("bad_command: the focus moved while the person was asked, so nothing was typed".into());
        }
        Ok(())
    }

    /// A context menu, or a click or Return that may run Paste: a paste is
    /// text, so it goes only where text may go. Some: done here.
    fn runs_menu(
        &mut self,
        c: &WireCommand,
        line: &Line,
        events: &[plan::PlannedEvent],
        target: Option<TargetBinding>,
    ) -> Result<Option<Value>, String> {
        use plan::PlannedEvent::{MouseDown, MouseMove, MouseUp};
        let at = events.iter().rev().find_map(|e| match e {
            MouseMove { x, y } => Some(Point { x: *x, y: *y }),
            _ => None,
        });
        let pressed = |b: Button| {
            let is = |e: &plan::PlannedEvent| matches!(e, MouseDown { button } | MouseUp { button } if *button == b);
            events.iter().any(is)
        };
        if pressed(Button::Right) {
            let at = at.unwrap_or_else(|| self.b.input.pointer());
            self.behind = Some(self.b.input.field_at(self.cfg.mode, target, at));
            return Ok(None);
        }
        if menu_key(line) {
            self.behind = Some(self.field(target));
            return Ok(None);
        }
        let keys: &[String] = match line {
            Line::Press { keys } => keys,
            Line::Hold { key } => std::slice::from_ref(key),
            _ => &[],
        };
        let has = |names: &[&str]| keys.iter().any(|k| names.contains(&k.as_str()));
        if self.cfg.platform.as_deref() == Some("windows")
            && has(&["cmd", "win", "rightcmd", "rightwin"])
            && has(&["v"])
        {
            return Err(format!(
                "bad_command: the clipboard history is for the person only; {BY_HAND}"
            ));
        }
        if has(&["escape", "esc"]) {
            self.behind = None;
            return Ok(None);
        }
        let click = pressed(Button::Left);
        if !click && !has(&["return", "enter", "space"]) {
            // A letter runs the menu's command that starts with it.
            if self.behind.is_some() && (enters_text(line) || matches!(line, Line::Type { .. })) {
                return Err(format!(
                    "bad_command: a menu may be open, so nothing was typed; {BY_HAND}"
                ));
            }
            return Ok(None);
        }
        let at = click.then(|| at.unwrap_or_else(|| self.b.input.pointer()));
        // Refused, the menu is still open: the next try is looked at the same.
        let behind = self.behind.clone();
        let done = match self.b.input.command(at, behind.is_some()) {
            Command::Other => None,
            Command::Unknown => {
                return Err(format!(
                    "bad_command: cannot tell whether this menu command pastes; {BY_HAND}"
                ));
            }
            Command::Paste => self.may_paste(c, at, behind, target)?,
        };
        self.behind = None;
        Ok(done)
    }

    /// Whether Paste, about to run, may: `behind` is the field its menu was
    /// opened on, else the one with focus. A password field asks. The question
    /// closes the menu, so that yes is carried out as Ctrl+V, in that very
    /// field only. Some: done here.
    fn may_paste(
        &mut self,
        c: &WireCommand,
        at: Option<Point>,
        behind: Option<Field>,
        target: Option<TargetBinding>,
    ) -> Result<Option<Value>, String> {
        const MOVED: &str = "bad_command: the focus moved, so nothing was pasted; look at the screen";
        let menu = behind.is_some();
        let field = match behind {
            Some(field) if self.field(target).window != field.window => return Err(MOVED.into()),
            Some(field) => field,
            None => self.field(target),
        };
        match field.secret {
            Secret::No => return Ok(None),
            Secret::Unknown => return Err(format!("bad_command: cannot tell where this would paste; {BY_HAND}")),
            Secret::Yes => {}
        }
        if !self.agreed("paste-password", "Paste in a password field".into())? {
            return Err("bad_command: the person did not agree to paste in a password field".into());
        }
        if !menu {
            return if self.moved(&field, true, target) {
                Err(MOVED.into())
            } else {
                Ok(None)
            };
        }
        let press = |keys: &[&str]| -> Vec<plan::PlannedEvent> {
            let down = keys.iter().map(|k| plan::PlannedEvent::KeyDown { key: (*k).into() });
            let up = keys
                .iter()
                .rev()
                .map(|k| plan::PlannedEvent::KeyUp { key: (*k).into() });
            down.chain(up).collect()
        };
        if self.b.input.command(at, false) == Command::Paste {
            self.post(c, &press(&["escape"]), target)?;
            std::thread::sleep(FOCUS_SETTLE);
        }
        if self.moved(&field, true, target) {
            return Err(MOVED.into());
        }
        self.post(c, &press(&["control", "v"]), target).map(Some)
    }

    /// Where a command's pointer goes on screen, from its batch frame's mapping.
    fn screen_point(&self, c: &WireCommand) -> Option<[f64; 2]> {
        let line = lines::parse(&c.line).ok()?;
        if let Some(r) = &c.element {
            // The middle of the element, as in the table the brain chose it from.
            let (_, table) = self.tables.iter().find(|(t, _)| *t == r.table)?;
            let e = table.iter().find(|e| e.n == Some(r.n))?;
            let (x, y) = self.mapping_for(c)?.to_global(e.x + e.w / 2, e.y + e.h / 2).ok()?;
            return Some([x, y]);
        }
        plan::plan(&line, &self.mapping_for(c)?)
            .ok()?
            .iter()
            .find_map(|e| match e {
                plan::PlannedEvent::MouseMove { x, y } => Some([*x, *y]),
                _ => None,
            })
    }

    /// The mapping of the frame a command was written for.
    fn mapping_for(&self, c: &WireCommand) -> Option<Mapping> {
        let seq = c.frame_seq.or(c.seq)?;
        self.frames.iter().find(|(s, _)| *s == seq).map(|(_, m)| *m)
    }

    fn send_results(&mut self) -> Result<(), String> {
        if self.finished.is_empty() {
            return Ok(());
        }
        let results = std::mem::take(&mut self.finished);
        self.results.extend(results.iter().cloned());
        self.send(ev::COMMAND_RESULTS, &CommandResults { results })
    }

    fn execute(&mut self, c: &WireCommand) -> CommandResult {
        let outcome = self.run(c);
        let at = self.now();
        match outcome {
            Ok(observed) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(observed),
            },
            Err(error) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(error),
                observed: None,
            },
        }
    }

    fn run(&mut self, c: &WireCommand) -> Result<Value, String> {
        if self.stopped {
            return Err("bad_command: stopped by the user".into());
        }
        let line = lines::parse(&c.line).map_err(|e| format!("bad_command: {e}"))?;
        if !line.posts_input() {
            if let Line::Ink { hint } = line {
                self.ink_hints.push(hint);
            }
            return Ok(json!({ "via": "noop" }));
        }
        let target = self.binding();
        safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, target.is_some())?;
        // Something may have come to the front since the yes for this command.
        if let Some((id, at, keys)) = self.yes.take()
            && id == c.cmd_id
            && self.moved(&at, keys, target)
        {
            return Err("bad_command: the focus moved after the person agreed, so nothing was done".into());
        }
        if line.is_element() {
            return self.run_element(c, &line);
        }
        if matches!(&line, Line::Release { key } if key == "all") {
            if self.cfg.mode == Mode::DryRun {
                return Ok(json!({ "via": "dry-run", "planned": ["release all"] }));
            }
            // The brain's own `release all` ends a drag where the pointer is.
            let released = self.release(false);
            return Ok(json!({ "via": "hid-events", "released": released }));
        }
        if let Line::Open { target } = &line {
            return self.open(target);
        }
        let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
        let mapping = self
            .frames
            .iter()
            .find(|(s, _)| *s == seq)
            .map(|(_, m)| *m)
            .ok_or("no_frame_mapping")?;
        let events = plan::plan(&line, &mapping)?;
        if self.cfg.mode == Mode::DryRun {
            let planned: Vec<String> = events.iter().map(ToString::to_string).collect();
            return Ok(json!({ "via": "dry-run", "planned": planned }));
        }
        if !self.still_in_field(&line) {
            return Err("bad_command: focus left the text field; look at the screen and click the field again".into());
        }
        if let Some(done) = self.runs_menu(c, &line, &events, target)? {
            return Ok(done);
        }
        let Line::Type { text } = &line else {
            if enters_text(&line) {
                let field = self.field(target);
                self.may_type(&field, target)?;
            }
            return self.post(c, &events, target);
        };
        // A typed Tab or Return can move into a password field: each part is
        // looked at once the one before it has moved the focus, and a slow
        // Tab gets a little longer.
        let mut done = json!({ "via": "noop" });
        let mut field = self.field(target);
        let cell = self.new_cell(c, target)?;
        let mut looks = 0;
        let mut tabbed = false;
        let (mut typed, total) = (0, text.chars().count());
        for part in text.split_inclusive(['\t', '\n']) {
            if part != "\t" && part != "\n" {
                let before = field.clone();
                while looks > 0 && field == before && before != Field::default() {
                    std::thread::sleep(FOCUS_SETTLE);
                    field = self.field(target);
                    looks -= 1;
                }
                // In a document a Tab is text; a one-line field it leaves.
                if tabbed && field == before && !before.id.is_empty() && self.one_line_field() {
                    return Err(format!(
                        "bad_command: Tab did not move the focus; {typed} of {total} characters were typed"
                    ));
                }
                self.may_type(&field, target).map_err(|e| {
                    let so_far = format!("only {typed} of {total} characters were typed");
                    if typed > 0 {
                        e.replace("nothing was typed", &so_far)
                    } else {
                        e
                    }
                })?;
            }
            tabbed = part.ends_with('\t');
            looks = if tabbed { 3 } else { 1 };
            done = self.type_part(c, part, &mapping, &field, &mut typed, total)?;
        }
        if let Some(cell) = cell {
            done["cell"] = cell.into();
        }
        Ok(done)
    }

    /// The spreadsheet cell the text goes into, if any. A text this task
    /// already typed goes only into a cell known to be another one: an arrow
    /// may have moved nothing. A busy spreadsheet is looked at again, briefly.
    fn new_cell(&mut self, c: &WireCommand, target: Option<TargetBinding>) -> Result<Option<String>, String> {
        let mut cell = self.b.input.cell(self.cfg.mode, target);
        let Some(used) = &c.not_cells else {
            return Ok(cell);
        };
        for _ in 0..2 {
            if cell.is_some() {
                break;
            }
            std::thread::sleep(FOCUS_SETTLE);
            cell = self.b.input.cell(self.cfg.mode, target);
        }
        if cell.as_ref().is_none_or(|cell| used.contains(cell)) {
            return Err(
                "bad_command: this text was already typed, and the current cell is not known to be another".into(),
            );
        }
        Ok(cell)
    }

    fn post(
        &mut self,
        c: &WireCommand,
        events: &[plan::PlannedEvent],
        target: Option<TargetBinding>,
    ) -> Result<Value, String> {
        match self.b.input.post(events, self.cfg.mode, target) {
            Ok(via) => Ok(json!({ "via": via })),
            Err(e) => {
                // Part of the events may have gone out: let go of anything
                // the agent still holds before reporting the failure.
                let released = self.release_input();
                if !released.is_empty() {
                    self.log.push(format!("released after a failed post: {released:?}"));
                }
                if self.cfg.platform.as_deref() == Some("windows")
                    && self.cfg.mode == Mode::Background
                    && e == "off_target_window"
                    && let Some(hint) = refusal_hint(events)
                {
                    self.refusals.push(InputRefusal {
                        cmd_id: c.cmd_id.clone(),
                        hint,
                    });
                }
                Err(e)
            }
        }
    }

    /// Let go of every key and button the agent holds (drive mode), as a stop
    /// does: a held mouse button goes back to where it went down first.
    /// Returns the names released; a failure is logged, never fatal.
    pub fn release_input(&mut self) -> Vec<String> {
        self.release(true)
    }

    fn release(&mut self, back: bool) -> Vec<String> {
        if self.cfg.mode.posts_nothing() {
            return Vec::new();
        }
        let res = if back {
            self.b.input.let_go()
        } else {
            self.b.input.release_all()
        };
        match res {
            Ok(names) => names,
            Err(e) => {
                self.log.push(format!("release failed: {e}"));
                Vec::new()
            }
        }
    }

    /// The OS user-input monitor, polled between brain messages and before
    /// every command.
    pub fn set_confirm_asker(&mut self, asker: ConfirmAsker) {
        self.asker = Some(asker);
    }

    pub fn set_command_observer(&mut self, observer: CommandObserver) {
        self.observer = Some(observer);
    }

    /// Push to talk: PCM16, 24 kHz, mono, sent while the talk keys are held.
    pub fn send_audio(&mut self, pcm: &[u8]) -> Result<(), String> {
        self.t
            .send_binary(audio_frame(MediaKind::AudioIn, self.started, &self.audio_seq, pcm)?)
    }

    /// The talk keys were let go: the brain transcribes what it got. `pointer`
    /// is where a spoken "click" lands (global physical pixels).
    pub fn end_audio(&mut self, pointer: Option<[f64; 2]>) -> Result<(), String> {
        self.send(ev::INPUT_AUDIO_END, &json!({ "pointer": pointer }))
    }

    /// Live voice: once `live.state` says on, `send_audio` goes to `provider`
    /// all the time, and it acts while the person talks. Replies are text.
    pub fn live_start(&mut self, provider: &str) -> Result<(), String> {
        self.send(ev::LIVE_START, &json!({ "provider": provider, "speak": false }))
    }

    pub fn live_stop(&mut self) -> Result<(), String> {
        if let Some(line) = self.line.take() {
            line.close();
        }
        self.send(ev::LIVE_STOP, &json!({}))
    }

    /// The connection is gone, though the brain never said so.
    pub fn lost(&self) -> bool {
        self.t.lost()
    }

    pub fn set_user_monitor(&mut self, monitor: UserMonitor) {
        self.monitor = Some(monitor);
    }

    /// Feed everything the user did since the last poll to the session.
    /// Returns the strongest decision (KillAll over Interrupt over Ignore).
    pub fn poll_user(&mut self) -> Result<Decision, String> {
        let events = match self.monitor.as_mut() {
            Some(m) => m(),
            None => return Ok(Decision::Ignore),
        };
        let mut strongest = Decision::Ignore;
        for e in events {
            match self.on_user_event(e)? {
                Decision::KillAll => strongest = Decision::KillAll,
                Decision::Interrupt if strongest == Decision::Ignore => strongest = Decision::Interrupt,
                _ => {}
            }
        }
        Ok(strongest)
    }

    /// `open "name"`: no input events. A session with a target app opens only
    /// that app (`Notepad` is `notepad.exe`) and no link. Dry-run plans it. A
    /// client with a launcher (`cfg.open`) opens in Drive only: a Start menu
    /// app, or an http(s) link once the person said yes to that link or, for
    /// this task, to its site (never by policy alone). Esc twice or a takeover while they decide is a no.
    fn open(&mut self, name: &str) -> Result<Value, String> {
        let target = open::parse(name)?;
        let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
        if let CaptureScope::Private { name: private, .. } = &self.cfg.scope {
            match &target {
                OpenTarget::App(a) if app(a) == app(private) => {}
                _ => return Err("off_target_app".into()),
            }
        }
        if self.cfg.mode == Mode::DryRun {
            return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
        }
        if !self.cfg.open {
            return Err("bad_command: this client cannot open apps or folders yet".into());
        }
        if matches!(self.cfg.scope, CaptureScope::Private { .. }) {
            return Err("bad_command: Private mode never opens apps or links".into());
        }
        if self.cfg.mode != Mode::Drive {
            return Err("bad_command: open works in Drive mode only".into());
        }
        if let OpenTarget::Link { url, host } = &target {
            let yes = self.agreed("open-link", format!("Open {host} ({url})"))?;
            self.log.push(format!("open link {yes}: {url}"));
            if !yes {
                return Err("bad_command: the person did not agree to open this link".into());
            }
        }
        let opened = self.b.input.open(&target)?;
        Ok(json!({ "via": "workspace", "open": target.kind(), "opened_app": opened }))
    }

    /// A question of this client's own. Only a yes counts, never a policy.
    fn agreed(&mut self, id: &str, summary: String) -> Result<bool, String> {
        let ask = ConfirmRequest {
            confirm_id: id.into(),
            cmd_id: None,
            summary,
            countdown_s: 15.0,
        };
        // What the person did before the question still counts as usual.
        if self.poll_user()? != Decision::Ignore || self.stopped {
            return Err(TAKEN_BACK.into());
        }
        let yes = self.cfg.confirm == ConfirmPolicy::Ask && self.ask(&ask)?;
        // Moving to Now and clicking it are the answer, not a takeover;
        // an Esc while the question was up still interrupts.
        Ok(!self.escape_since()? && yes)
    }

    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<Value, String> {
        let target = self.binding().ok_or("no_target_app")?;
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => unreachable!(),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let (_, table) = self.tables.iter().find(|(t, _)| *t == r.table).ok_or("stale_target")?;
        let el = table.iter().find(|e| e.n == Some(n)).cloned().ok_or("stale_target")?;
        // Re-read: the element must still be there with the same role, name and frame.
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let tree = self.b.ax.tree(target, m.region, m.frame)?;
        let (now, _) = privacy::element_table(&tree, target, m.frame);
        let same = |e: &AxElement| {
            e.role == el.role
                && (
                    e.title.as_ref(),
                    e.label.as_ref(),
                    e.placeholder.as_ref(),
                    e.id.as_ref(),
                ) == (
                    el.title.as_ref(),
                    el.label.as_ref(),
                    el.placeholder.as_ref(),
                    el.id.as_ref(),
                )
                && (e.x - el.x).abs() <= 1
                && (e.y - el.y).abs() <= 1
                && (e.w - el.w).abs() <= 1
                && (e.h - el.h).abs() <= 1
        };
        let current = now.into_iter().find(same).ok_or("stale_target")?;
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => unreachable!(),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        // Background mode must not steal foreground focus (#747): a Focus
        // action (or Press on a text field, which focuses) is refused
        // recoverably so the planner can use coordinates or ask for Drive.
        // Dry-run above already planned it without posting anything.
        if self.cfg.mode == Mode::Background
            && (matches!(action, AxAction::Focus)
                || (matches!(action, AxAction::Press)
                    && matches!(current.role.as_str(), "field" | "combobox" | "document")))
        {
            return Err(
                "background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode"
                    .into(),
            );
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        let behind = self.behind.clone();
        if action == AxAction::Press {
            let names = [&current.title, &current.label];
            if names.iter().any(|n| n.as_deref().is_some_and(backend::is_paste)) {
                if let Some(done) = self.may_paste(c, None, behind, Some(target))? {
                    self.behind = None;
                    return Ok(done);
                }
            } else if behind.is_some() && names.iter().all(|n| n.is_none()) {
                return Err(format!(
                    "bad_command: cannot tell whether this menu command pastes; {BY_HAND}"
                ));
            }
        }
        self.behind = None;
        let via = self.b.ax.act(target, &current, &action)?;
        Ok(json!({ "via": via, "element": read_back }))
    }

    /// After a question the person answered with the pointer or keys: the
    /// clicks and moves were the answer; an Esc counts as usual (interrupt,
    /// or stop everything when it is the second).
    fn escape_since(&mut self) -> Result<bool, String> {
        let events = self.monitor.as_mut().map(|m| m()).unwrap_or_default();
        for e in events {
            if matches!(e.kind, UserEventKind::KeyDown { escape: true }) && self.on_user_event(e)? != Decision::Ignore {
                return Ok(true);
            }
        }
        Ok(self.stopped)
    }

    /// Feed one user input event from the OS monitor. Esc twice stops the
    /// session for good; other user input NACKs what is in flight, and with
    /// `steer` the task is held instead of ended.
    ///
    /// Takeover follows the macOS client: it applies while commands are in
    /// flight or the agent holds a key or button, and not in background or
    /// guide mode (the user keeps working elsewhere there). Esc twice applies
    /// in every mode. Both let go of whatever the agent holds.
    pub fn on_user_event(&mut self, e: UserEvent) -> Result<Decision, String> {
        let interrupts = !matches!(self.cfg.mode, Mode::Background | Mode::Guide);
        let busy = interrupts && (!self.queue.is_empty() || !self.b.input.held().is_empty());
        let d = self.arbiter.observe(e, busy);
        let scope = match d {
            Decision::Ignore => {
                if let Some(h) = self.hold.as_mut()
                    && e.tag != safety::EVENT_TAG
                    && !matches!(e.kind, UserEventKind::KeyUp | UserEventKind::MouseUp)
                {
                    h.moves_only &= e.kind == UserEventKind::MouseMove;
                    h.last_input = Instant::now();
                }
                return Ok(d);
            }
            Decision::Interrupt if self.cfg.steer => {
                self.pause(e.kind == UserEventKind::MouseMove)?;
                return Ok(d);
            }
            Decision::Interrupt => {
                self.takeover = Some(e.kind);
                NackScope::UserInput
            }
            Decision::KillAll => {
                self.stopped = true;
                NackScope::Escape
            }
        };
        self.take_back(scope)?;
        Ok(d)
    }

    fn taken_back(&self, cmd_id: String) -> CommandResult {
        CommandResult {
            cmd_id,
            ok: false,
            at: self.now(),
            error: Some(TAKEN_BACK.into()),
            observed: None,
        }
    }

    /// Let go of everything and NACK every command not finished yet.
    fn take_back(&mut self, scope: NackScope) -> Result<(), String> {
        let released = self.release_input();
        self.wake = None;
        let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
        for id in &cmd_ids {
            let r = self.taken_back(id.clone());
            self.finished.push(r);
        }
        let nack = InputNack {
            scope,
            cmd_ids,
            released,
        };
        self.send(ev::INPUT_NACK, &nack)?;
        self.send_results()
    }

    /// `client.state` with the pointer and held keys. `frontmost` is the
    /// frontmost app instance; only the target's name is ever sent.
    pub fn send_state(
        &mut self,
        held: Vec<String>,
        pointer: Point,
        frontmost: Option<TargetBinding>,
    ) -> Result<(), String> {
        let state = ClientState {
            held,
            frontmost_app: privacy::frontmost_for_wire(frontmost, &self.cfg.scope),
            pointer,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            ax_focus: None,
        };
        self.send(ev::CLIENT_STATE, &state)
    }

    /// The CLI prints these once at exit, after releasing input.
    pub fn refusal_hints(&self) -> impl Iterator<Item = String> + '_ {
        self.refusals.iter().map(|r| format!("{}: {}", r.cmd_id, r.hint))
    }
}

/// Exit, an error or a panic: never leave a key or button down.
impl<T: Transport> Drop for Client<T> {
    fn drop(&mut self) {
        let _ = self.release_input();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_hint_needs_one_unambiguous_input_family() {
        use crate::lines::parse;
        use crate::plan::plan;
        let m = Mapping {
            region: [0.0, 0.0, 10.0, 10.0],
            frame: [10, 10],
        };
        let planned = |l: &str| plan(&parse(l).unwrap(), &m).unwrap();
        assert_eq!(refusal_hint(&planned("click 1 1")), Some(POINTER_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned(r#"type "x""#)), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("press a")), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("wait 10")), None, "sleeps only");
        assert_eq!(refusal_hint(&[]), None, "nothing to post");
        let mixed = [planned("click 1 1"), planned("press a")].concat();
        assert_eq!(refusal_hint(&mixed), None, "both families: no guess");
    }
}
