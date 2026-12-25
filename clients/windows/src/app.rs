//! The Windows app (`freefall-app`): a notification-area icon, a window to ask
//! in, confirmations, the companion and push to talk, around one brain
//! session. This module is the pure part (what the window shows, how the
//! brain is started, which key the brain needs), tested on any OS; the Win32
//! shell is `win/app.rs`.

use std::sync::mpsc::Sender;

use freefall_client_core::lines::{self, Line};
use freefall_client_core::plan::Mapping;
use freefall_client_core::protocol::brain::{LiveState, Speaker};
use freefall_client_core::protocol::{BrainEvent, Mode};

use crate::lang::tr;
use crate::update::Update;

pub const BRAIN_URL: &str = "ws://127.0.0.1:8765/v1/session";
/// The model when none is saved: the scripted demo, no key and no network.
pub const DEMO_MODEL: &str = "fake:demo";
/// The Model list: each vendor's default in the macOS app (BrainLaunch
/// providers), plus gpt-6.1-terra; any other `vendor:model` can be typed.
pub const MODELS: &[&str] = &[
    "openrouter:anthropic/claude-haiku-5.5",
    "openai:gpt-6-luna",
    "openai:gpt-6.1-terra",
    "anthropic:claude-haiku-5-5",
    "gemini:gemini-3.1-flash-lite",
    "deepseek:deepseek-flash",
    DEMO_MODEL,
];
/// Confirmation countdown, seconds: time to read the question and reach Now
/// (3 s, the macOS default, was too short). No answer is still a no.
pub const COUNTDOWN_S: f64 = 15.0;
/// Where saved keys live in Windows Credential Manager: `Freefall:<ENV NAME>`.
pub const CREDENTIAL_PREFIX: &str = "Freefall:";
/// Push-to-talk speech when an OpenAI key is saved. Named to the brain with
/// `--stt`: it started with `--only-named-hosted`, so it sends voice only to a
/// service it was told.
pub const SPEECH_MODEL: &str = "openai:gpt-transcribe";

/// A recording whose loudest sample stays under this (about -36 dBFS) has no
/// clear speech in it.
pub const FAINT: u16 = 520;
pub const FAINT_MIC: &str =
    "The microphone hears almost nothing. Speak closer, or raise its level in Windows Settings > System > Sound.";

/// The loudest sample of PCM16.
pub fn peak(pcm: &[u8]) -> u16 {
    pcm.chunks_exact(2)
        .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs())
        .max()
        .unwrap_or(0)
}

/// Worker thread -> window.
#[derive(Debug)]
pub enum ToUi {
    /// The one-line state under the ask field.
    Status(String),
    /// A line for the history (a result, an error).
    Line(String),
    /// Something to know that is no result (who gets the voice): history only.
    Note(String),
    /// The microphone, of the talk keys or of Live, gives sound from here on.
    MicOn,
    /// Recording and any task ended at once, not by the brain (Esc twice, no
    /// microphone), and why.
    Halted(String),
    /// A reply from the brain: listed, and spoken when Speak replies is on.
    Say(String),
    /// Where the next command acts (global physical pixels), and what it is.
    Point(Option<[f64; 2]>, String),
    /// Ask the person; send the answer on `reply` (false when the countdown
    /// ends, None when they correct the task instead).
    Confirm {
        summary: String,
        seconds: f64,
        reply: Sender<Option<bool>>,
    },
    /// The running task is on hold (true: only the mouse moved, so it goes on
    /// by itself), or no longer.
    Held(Option<bool>),
    /// The task ended: hide the companion.
    Idle,
    /// Guide mode ink to draw (global physical pixels), or `Ink::Clear`.
    Ink(Ink),
    Live(Live),
    /// This request ended well: it can be saved under a name.
    Finished(String),
    /// The daily check, or the download, ended: a newer version, if any.
    Update(Result<Option<Update>, String>),
    /// News of the voice for this PC: percent downloaded (100: it is ready),
    /// or why it failed; and which download.
    Voice(u32, Result<u8, String>),
    /// `freefall chatgpt <action>` ended: the sign-in now, or why it failed.
    Plan(&'static str, Result<Plan, String>),
}

/// News of Live voice.
#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    /// The model listens.
    On,
    /// It ended, by itself when there is a reason.
    Off(Option<String>),
    /// What was said so far, by the person or by Freefall.
    Text { mine: bool, text: String, done: bool },
    /// Dollars so far, and what the provider refused.
    Cost(f64, Option<String>),
    /// No more sound of the microphone goes to the provider, or it does again.
    Muted(bool),
}

/// The Live voice model. It needs an OpenAI key: a ChatGPT plan has no voice.
pub const LIVE_MODEL: &str = "openai-realtime:gpt-realtime-2.1";
/// The speech model of the voice on this PC (audio/local_speech.py).
pub const LOCAL_SPEECH: &str = "parakeet:v3";
/// Live with it: nothing said leaves this PC, and it costs nothing.
pub const LOCAL_LIVE: &str = "local-voice:parakeet:v3";
pub const VOICE_OFFER: &str = "Which voice?\n\n\
    Yes: the voice on this PC. It is free and what you say stays here. Freefall downloads it once (670 MB).\n\n\
    No: the OpenAI voice. It is paid with your OpenAI API key.\n\n\
    You can change this in Settings.";
pub const LOCAL_CONSENT: &str = "Live voice on this PC\n\n\
    While it is on, this PC writes down what the microphone hears, and Freefall does it as if you had typed it: \
    also what someone else says near you. Mute closes the microphone. Say \"stop\" to stop the task.\n\n\
    Your voice stays on this PC. What was said goes, with your screen, to the model chosen in Settings.\n\n\
    The Windows voice reads the replies, and the microphone waits meanwhile. \
    It ends by itself after 2 minutes of silence. Start?";
/// A line of `freefall speech-model install`: percent done (100: ready), or why it failed.
pub fn voice_news(line: &str) -> Option<Result<u8, String>> {
    if line == "ready" {
        return Some(Ok(100));
    }
    if let Some(why) = line.strip_prefix("error ") {
        return Some(Err(why.into()));
    }
    let done: f32 = line.strip_prefix("progress ")?.parse().ok()?;
    Some(Ok(((done * 100.0) as u8).min(99)))
}

/// Live ends by itself after this long without a word or a step.
pub const LIVE_QUIET: std::time::Duration = std::time::Duration::from_secs(2 * 60);
/// The daily limit, as Settings offers it.
pub const LIVE_MINUTES: [(u32, &str); 4] = [(10, "10 min"), (30, "30 min"), (60, "1 hour"), (120, "2 hours")];
/// One conversation costs at most about this.
pub const LIVE_MAX_USD: f64 = 1.0;
pub const LIVE_CONSENT: &str = "Live voice\n\n\
    While it is on, your microphone goes to OpenAI all the time, not only when you ask something. \
    When you ask for something, the model chosen in Settings does it, as for a typed task, and gets your screen.\n\n\
    The voice is paid with your OpenAI API key, not with your ChatGPT plan. \
    The cost shows while it runs. It ends by itself after 2 minutes of silence, at about $1, \
    or at the daily limit in Settings. Mute closes the microphone.\n\n\
    It answers in writing. Start?";

/// Why Live must end now, if it must: `quiet` since the last word or step,
/// `left` of today's minutes.
pub fn live_over(quiet: std::time::Duration, left: std::time::Duration, usd: f64) -> Option<String> {
    if usd >= LIVE_MAX_USD {
        Some(format!("Live ended: it reached ${LIVE_MAX_USD:.0}."))
    } else if left.is_zero() {
        Some(LIVE_DAY_OVER.into())
    } else if quiet >= LIVE_QUIET {
        Some("Live ended: 2 minutes of silence.".into())
    } else {
        None
    }
}

pub const LIVE_CANNOT_OPEN: &str =
    "Error: Live opens apps only in Drive mode, with Private mode empty. Choose Drive above, then start Live again.";

pub const LIVE_DAY_OVER: &str = "Live voice reached its limit for today. You can change it in Settings.";

/// Which Live session the brain's `live.state` is about, when one is stopped
/// and the next started at once. The brain answers in order: each start gets
/// "on" or an error, each stop a plain "off".
#[derive(Default)]
pub struct LiveStarts(u32);

impl LiveStarts {
    pub fn asked(&mut self) {
        self.0 += 1;
    }

    /// Whether this news is about the last session asked for.
    pub fn news(&mut self, state: &LiveState) -> bool {
        let of_a_start = state.on || state.error.as_deref().is_some_and(|e| e != "live session closed");
        if of_a_start {
            self.0 = self.0.saturating_sub(1);
        }
        self.0 == 0
    }
}

pub const STILL_TALKING: &str = "Still taking what you just said: start Live again in a moment.";

/// Window -> worker thread.
#[derive(Debug)]
pub enum ToWorker {
    /// A task, or a correction of the running one.
    Task(String),
    /// Hold the running task, and go on with it.
    Pause,
    Resume,
    Stop,
    Mode(Mode),
    /// PCM16, 24 kHz, mono, while the talk keys are held.
    Audio(Vec<u8>),
    /// Start Live voice with what is left of today's minutes, or end it (None).
    /// Its microphone does not come this way.
    Live(Option<std::time::Duration>),
    /// The talk keys were let go, with the pointer then.
    AudioEnd(Option<[f64; 2]>),
    /// Saved settings changed: a new session (and brain) on the next ask.
    Reconfigure(Box<Settings>),
    /// The window that was in front when the person asked (not Freefall's):
    /// the app Background mode works in when no Private app is set.
    Target(Option<isize>),
    Quit,
}

/// The brain vendor that uses the person's ChatGPT plan.
pub const PLAN_VENDOR: &str = "chatgpt-plan:";
/// Where ChatGPT shows and limits what apps use.
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";

/// The Sign in with ChatGPT state, as `freefall chatgpt` prints it. The
/// tokens stay with the brain: the app never sees them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    pub signed_in: bool,
    pub account: String,
    pub models: Vec<String>,
    pub note: String,
}

impl Plan {
    pub fn parse(text: &str) -> Plan {
        let mut p = Plan::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            match k {
                "signed_in" => p.signed_in = v == "true",
                "account" => p.account = v.into(),
                "model" => p.models.push(format!("{PLAN_VENDOR}{v}")),
                "note" => p.note = v.into(),
                _ => {}
            }
        }
        p
    }

    /// What the command's end means: its lines, or its `error:` line.
    pub fn outcome(ok: bool, stdout: &str, stderr: &str) -> Result<Plan, String> {
        if ok {
            return Ok(Plan::parse(stdout));
        }
        let error = stderr.lines().rev().find_map(|l| l.strip_prefix("error: "));
        Err(error.unwrap_or("ChatGPT sign-in was cancelled.").into())
    }

    /// The Model list: the plan's models first, then MODELS.
    pub fn list(&self) -> Vec<String> {
        let known = MODELS.iter().map(|m| m.to_string());
        self.models.iter().cloned().chain(known).collect()
    }

    /// The model to use after a sign-in: the same one as now if the plan has
    /// it, else the first of MODELS it has, else its first.
    pub fn pick(&self, current: &str) -> Option<String> {
        std::iter::once(current)
            .chain(MODELS.iter().copied())
            .filter_map(|m| m.strip_prefix("openai:").or_else(|| m.strip_prefix(PLAN_VENDOR)))
            .map(|m| format!("{PLAN_VENDOR}{m}"))
            .find(|m| self.models.contains(m))
            .or_else(|| self.models.first().cloned())
    }
}

/// What the app remembers between runs (never a key: keys are in Credential
/// Manager). One `name=value` per line in `%APPDATA%\Freefall\app.txt`.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub model: String,
    pub mode: Mode,
    pub drive_allowed: bool,
    /// Speak replies with the Windows voice, on this computer (off by default, as on macOS).
    pub speak: bool,
    /// Private mode: share and read only this app (an executable name, as
    /// `--private`); empty shares the full screen.
    pub private: String,
    /// The person accepted what is sent and to whom (asked once, before any frame).
    pub disclosed_to: Option<String>,
    /// The person's standing instructions, sent to the model with every task.
    pub instructions: String,
    pub pointer: PointerSpeed,
    /// The language spoken (LANGUAGES); empty until it is taken from Windows.
    pub language: String,
    /// The person was told once that tasks now use their ChatGPT plan.
    pub plan_told: bool,
    /// Live voice: minutes a day, and the seconds used on `live_day`.
    pub live_minutes: u32,
    pub live_day: String,
    pub live_used: u64,
    /// The voice is written down on this PC, not by OpenAI.
    pub local_voice: bool,
    /// They were asked which voice, and told what the one on this PC does.
    pub voice_asked: bool,
    pub voice_told: bool,
    /// The talk keys (a name in TALK_KEYS).
    pub talk_keys: String,
    /// Ask GitHub at each start and once a day for a newer version; the day it last answered,
    /// and the newer version it named (empty: none).
    pub update_check: bool,
    pub update_day: String,
    pub update_to: String,
}

/// The talk keys to choose from: Ctrl and, with Shift or not, a virtual key
/// (Space, F9).
pub const TALK_KEYS: [(&str, bool, u32); 3] = [
    ("Ctrl+Space", false, 0x20),
    ("Ctrl+Shift+Space", true, 0x20),
    ("Ctrl+Shift+F9", true, 0x78),
];
pub const NO_TALK_KEYS: &str = "the talk keys (unavailable: another program has them)";

/// The keys to try, the chosen ones first, as places in TALK_KEYS.
pub fn talk_order(chosen: &str) -> [usize; 3] {
    let first = TALK_KEYS.iter().position(|k| k.0 == chosen).unwrap_or(0);
    let mut order = [0, 1, 2];
    order[..=first].rotate_right(1);
    order
}

/// How fast the pointer crosses the screen in Drive.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PointerSpeed {
    Slow,
    #[default]
    Normal,
    Fast,
}

pub const POINTER_SPEEDS: [(PointerSpeed, &str); 3] = [
    (PointerSpeed::Slow, "Slow"),
    (PointerSpeed::Normal, "Normal"),
    (PointerSpeed::Fast, "Fast"),
];

impl PointerSpeed {
    /// Milliseconds for a move across a screen; a short one takes less.
    pub fn ms(self) -> u64 {
        match self {
            PointerSpeed::Slow => 700,
            PointerSpeed::Normal => 300,
            PointerSpeed::Fast => 100,
        }
    }
}

/// Push-to-talk languages: the brain's `--stt-language` code, its name, and
/// Windows' primary language number.
pub const LANGUAGES: [(&str, &str, u16); 5] = [
    ("auto", "Automatic", 0),
    ("fr", "Français", 0x0C),
    ("en", "English", 0x09),
    ("ar", "العربية", 0x01),
    ("es", "Español", 0x0A),
];

/// The spoken language for Windows' own (a LANGID).
pub fn language_of(langid: u16) -> &'static str {
    LANGUAGES.iter().find(|l| l.2 == langid & 0x3FF).map_or("auto", |l| l.0)
}

/// The most the brain takes (MAX_INSTRUCTIONS_CHARS in server/session.py).
pub const MAX_INSTRUCTIONS: usize = 2000;

/// Text of several lines as one settings line, and back.
fn escaped(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\r', "").replace('\n', "\\n")
}

fn unescaped(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match if c == '\\' { chars.next() } else { None } {
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push(c),
        }
    }
    out
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: DEMO_MODEL.into(),
            // Dry-run until the person picks a mode that acts.
            mode: Mode::DryRun,
            drive_allowed: false,
            speak: false,
            private: String::new(),
            disclosed_to: None,
            instructions: String::new(),
            pointer: PointerSpeed::default(),
            language: String::new(),
            plan_told: false,
            live_minutes: 30,
            live_day: String::new(),
            live_used: 0,
            local_voice: false,
            voice_asked: false,
            voice_told: false,
            talk_keys: TALK_KEYS[0].0.into(),
            update_check: true,
            update_day: String::new(),
            update_to: String::new(),
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim();
            match k.trim() {
                "model" if !v.is_empty() => s.model = v.into(),
                "mode" => s.mode = Mode::parse(v).unwrap_or(s.mode),
                "drive_allowed" => s.drive_allowed = v == "true",
                "private" => s.private = v.into(),
                "plan_told" => s.plan_told = v == "true",
                "live_minutes" => {
                    let known = LIVE_MINUTES.iter().find(|m| m.0.to_string() == v);
                    s.live_minutes = known.map_or(s.live_minutes, |m| m.0);
                }
                "live_day" => s.live_day = v.into(),
                "live_used" => s.live_used = v.parse().unwrap_or(0),
                "local_voice" => s.local_voice = v == "true",
                "voice_asked" => s.voice_asked = v == "true",
                "voice_told" => s.voice_told = v == "true",
                "speak" => s.speak = v == "true",
                "talk_keys" if TALK_KEYS.iter().any(|k| k.0 == v) => s.talk_keys = v.into(),
                "update_check" => s.update_check = v != "false",
                "update_day" => s.update_day = v.into(),
                "update_to" => s.update_to = v.into(),
                "instructions" => s.instructions = unescaped(v),
                "pointer" => {
                    let known = POINTER_SPEEDS.iter().find(|p| p.1 == v);
                    s.pointer = known.map_or(s.pointer, |p| p.0);
                }
                "language" if LANGUAGES.iter().any(|l| l.0 == v) => s.language = v.into(),
                "disclosed_to" if !v.is_empty() => s.disclosed_to = Some(v.into()),
                _ => {}
            }
        }
        if s.mode == Mode::Drive && !s.drive_allowed {
            s.mode = Mode::DryRun;
        }
        s
    }

    pub fn format(&self) -> String {
        format!(
            "model={}\nmode={}\ndrive_allowed={}\nspeak={}\nprivate={}\ndisclosed_to={}\ninstructions={}\npointer={:?}\nlanguage={}\nplan_told={}\nlive_minutes={}\nlive_day={}\nlive_used={}\ntalk_keys={}\nupdate_check={}\nupdate_day={}\nupdate_to={}\nlocal_voice={}\nvoice_asked={}\nvoice_told={}\n",
            self.model,
            self.mode.as_str(),
            self.drive_allowed,
            self.speak,
            self.private,
            self.disclosed_to.as_deref().unwrap_or_default(),
            escaped(&self.instructions),
            self.pointer,
            self.language,
            self.plan_told,
            self.live_minutes,
            self.live_day,
            self.live_used,
            self.talk_keys,
            self.update_check,
            self.update_day,
            self.update_to,
            self.local_voice,
            self.voice_asked,
            self.voice_told
        )
    }

    /// What is left of the Live minutes on `day`.
    pub fn live_left(&self, day: &str) -> std::time::Duration {
        let used = if self.live_day == day { self.live_used } else { 0 };
        std::time::Duration::from_secs((u64::from(self.live_minutes) * 60).saturating_sub(used))
    }

    /// Live voice ran for this long on `day`.
    pub fn live_ran(&mut self, day: String, time: std::time::Duration) {
        if self.live_day != day {
            (self.live_day, self.live_used) = (day, 0);
        }
        self.live_used += time.as_secs();
    }

    /// Who gets the screen, voice and app text for this model.
    pub fn provider(&self) -> String {
        provider_name(&self.model)
    }

    /// Everyone who gets something: the model's company, and OpenAI for the
    /// voice when push to talk goes to OpenAI speech (`speech`: an OpenAI
    /// key is saved, so the app names SPEECH_MODEL to the brain).
    pub fn audience(&self, speech: bool) -> String {
        let p = self.provider();
        if self.local_voice {
            format!("{p}{NO_VOICE}")
        } else if speech && p != "OpenAI" {
            format!("{p}, and OpenAI for your voice")
        } else {
            p
        }
    }

    /// The one-time disclosure must be accepted, before a typed ask or push
    /// to talk, and again when who gets the data changes.
    pub fn needs_disclosure(&self, speech: bool) -> bool {
        let told = self.disclosed_to.as_deref();
        // Who was told of more agreed to less.
        let more = self.local_voice && told.is_some_and(|t| t.split(", and").next() == Some(&self.provider()));
        !more && told != Some(self.audience(speech).as_str())
    }
}

/// The app a session works in: the Private app when one is set; otherwise,
/// in Background mode, the app that was in front when the person asked (as
/// the macOS app acts in the app you are using); otherwise none.
#[derive(Debug, Clone, PartialEq)]
pub enum TargetChoice {
    None,
    Named(String),
    Front(isize),
    /// Background with nothing to work in.
    Missing,
}

pub fn choose_target(s: &Settings, front: Option<isize>) -> TargetChoice {
    let private = s.private.trim();
    if !private.is_empty() {
        return TargetChoice::Named(private.into());
    }
    match (s.mode, front) {
        (Mode::Background, Some(h)) => TargetChoice::Front(h),
        (Mode::Background, None) => TargetChoice::Missing,
        _ => TargetChoice::None,
    }
}

/// An app's name from its image path: `C:\x\Notepad.exe` is `Notepad`.
pub fn app_name(image_path: &str) -> String {
    let file = image_path.rsplit(['\\', '/']).next().unwrap_or(image_path);
    file.strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file)
        .to_string()
}

/// The app icon, drawn in code (no resource compiler): a Freefall-blue disc
/// with a white dot, edges smoothed. `size`x`size` BGRA pixels, top row first.
pub fn icon_pixels(size: u32) -> Vec<u32> {
    let c = size as f64 / 2.0;
    let cover = |d: f64, r: f64| (r - d + 0.5).clamp(0.0, 1.0);
    let mut px = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f64 + 0.5 - c).powi(2) + (y as f64 + 0.5 - c).powi(2)).sqrt();
            let disc = cover(d, c - 1.0);
            let dot = cover(d, c * 0.32);
            let (r, g, b) = (
                0x3B as f64 + (255.0 - 0x3B as f64) * dot,
                0x8A as f64 + (255.0 - 0x8A as f64) * dot,
                0xF5 as f64 + (255.0 - 0xF5 as f64) * dot,
            );
            let a = (disc * 255.0).round() as u32;
            px.push(a << 24 | (r.round() as u32) << 16 | (g.round() as u32) << 8 | b.round() as u32);
        }
    }
    px
}

/// One v1 ink line on screen, in global physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ink {
    Circle { center: [f64; 2], radius: f64 },
    Arrow { from: [f64; 2], to: [f64; 2] },
    Highlight { rect: [f64; 4] },
    Clear,
}

/// A Guide line (`circle X Y R`, `arrow X1 Y1 X2 Y2`, `highlight X Y W H`,
/// `clear`, in frame pixels) placed on screen with its frame's mapping. Only
/// lines the core accepts as ink (lines::parse) are drawn.
pub fn ink(line: &str, m: &Mapping) -> Option<Ink> {
    if !matches!(lines::parse(line), Ok(Line::Ink { .. })) {
        return None;
    }
    let mut words = line.split_whitespace();
    let verb = words.next()?;
    let n: Vec<i64> = words.map(|w| w.parse().ok()).collect::<Option<_>>()?;
    let at = |x: i64, y: i64| m.to_global(x, y).ok().map(|(x, y)| [x, y]);
    let scale = m.region[2] / m.frame[0].max(1) as f64;
    match (verb, n.as_slice()) {
        ("circle", [x, y, r]) => Some(Ink::Circle {
            center: at(*x, *y)?,
            radius: *r as f64 * scale,
        }),
        ("arrow", [x, y, u, v]) => Some(Ink::Arrow {
            from: at(*x, *y)?,
            to: at(*u, *v)?,
        }),
        ("highlight", [x, y, w, h]) => {
            let [l, t] = at(*x, *y)?;
            Some(Ink::Highlight {
                rect: [
                    l,
                    t,
                    *w as f64 * scale,
                    *h as f64 * m.region[3] / m.frame[1].max(1) as f64,
                ],
            })
        }
        ("clear", []) => Some(Ink::Clear),
        _ => None,
    }
}

pub fn provider_name(model: &str) -> String {
    match model.split(':').next().unwrap_or_default() {
        "openai" | "openai-realtime" | "chatgpt-plan" => "OpenAI".into(),
        "anthropic" => "Anthropic".into(),
        "gemini" | "gemini-live" | "gemini-computer-use" => "Google".into(),
        "openrouter" => "OpenRouter".into(),
        "deepseek" => "DeepSeek".into(),
        "fake" => "no one (the offline demo)".into(),
        "ollama" | "lmstudio" | "vllm" => "a model on this computer".into(),
        other => other.into(),
    }
}

const NO_VOICE: &str = ", without your voice";

/// The disclosure, as the macOS app words it.
pub fn disclosure(provider: &str) -> String {
    if let Some(provider) = provider.strip_suffix(NO_VOICE) {
        return format!(
            "Freefall sends your screen and the text of the app you are using to {provider}, \
             while it is running. Your voice stays on this PC. Press Esc twice to stop everything."
        );
    }
    format!(
        "Freefall sends your screen, your voice and the text of the app you are using to {provider}, \
         while it is running. Press Esc twice to stop everything."
    )
}

/// The error codes the brain sends right before the end of the same task.
const TASK_FAILED: [&str; 8] = [
    "partial",
    "unverified",
    "max_turns",
    "timeout",
    "stopped",
    "stuck",
    "error",
    "task",
];

/// A task that did not end as done: not verified, partly done, blocked or
/// stopped, from the brain's last note about it.
fn how_it_ended(t: &freefall_client_core::protocol::TaskUpdated) -> String {
    let last = t.notes.as_array().map_or(Some(&t.notes), |all| all.last());
    let note = last.and_then(|n| n.as_str()).unwrap_or_default();
    let said = [
        "Not verified: ",
        "Partly done: ",
        "Waiting for you: ",
        "Answer: ",
        "Stopped. ",
        "Stopped before any action",
    ];
    if note.is_empty() || note == "Task stopped" {
        format!("Stopped: {}", t.title)
    } else if said.iter().any(|s| note.starts_with(s)) {
        note.into()
    } else if let Some(why) = note.strip_prefix("Task stopped: ") {
        format!("Stopped: {why}")
    } else {
        format!("Blocked: {}", note.strip_prefix("Stopped: ").unwrap_or(note))
    }
}

/// What the window shows for a brain event, if anything.
pub fn describe(event: &BrainEvent) -> Option<ToUi> {
    match event {
        BrainEvent::Label(l) => Some(ToUi::Status(l.label.clone())),
        // Only Freefall's own questions have a French version.
        BrainEvent::Say(s) => Some(ToUi::Say(tr(&s.text).into())),
        // The end of the task, just after, says it in the right words.
        BrainEvent::Error(e) if TASK_FAILED.contains(&e.code.as_str()) => None,
        BrainEvent::Error(e) => Some(ToUi::Line(format!("Error: {}", e.message))),
        BrainEvent::TaskUpdated(t) => match t.state.as_str() {
            "done" => Some(ToUi::Line(format!("Done: {}", t.title))),
            "stopped" => Some(ToUi::Line(how_it_ended(t))),
            _ => None,
        },
        BrainEvent::LiveState(l) if l.on => Some(ToUi::Live(Live::On)),
        BrainEvent::LiveState(l) => Some(ToUi::Live(Live::Off(l.error.clone()))),
        BrainEvent::LiveTranscript(t) => Some(ToUi::Live(Live::Text {
            mine: t.role == Speaker::User,
            text: t.text.clone(),
            done: t.is_final == Some(true),
        })),
        BrainEvent::LiveUsage(u) => Some(ToUi::Live(Live::Cost(u.cost_usd, u.error.clone()))),
        BrainEvent::LiveMuted(m) => Some(ToUi::Live(Live::Muted(m.on))),
        _ => None,
    }
}

/// Freefall's drawn pointer, one step (15 ms) nearer to where it acts: quick,
/// then slower, there after about a fifth of a second.
pub fn glide(from: [f64; 2], to: [f64; 2]) -> [f64; 2] {
    let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
    if f64::hypot(dx, dy) < 2.0 {
        to
    } else {
        [from[0] + dx * 0.4, from[1] + dy * 0.4]
    }
}

/// "Done: x" and "Stopped: x" with how long it took.
pub fn timed(line: ToUi, took: std::time::Duration) -> ToUi {
    match line {
        ToUi::Line(l) if l.starts_with("Done: ") || l.starts_with("Stopped: ") => {
            ToUi::Line(format!("{l} ({:.0} s)", took.as_secs_f64()))
        }
        other => other,
    }
}

/// The task is over: done or stopped, or the brain went back to listening
/// (as the core treats "Paused" and "Listening"). Frames stop here. `labels`:
/// those of the session so far, this one included. The first is only the
/// brain's greeting, which comes after the first task was sent. An error
/// before the brain is `at_work` refuses the request: no task will ever end.
pub fn task_ended(event: &BrainEvent, labels: usize, at_work: bool) -> bool {
    match event {
        BrainEvent::Error(_) => !at_work,
        BrainEvent::Label(_) if labels <= 1 => false,
        BrainEvent::TaskUpdated(t) => matches!(t.state.as_str(), "done" | "stopped"),
        BrainEvent::Label(l) => matches!(l.label.as_str(), "Paused" | "Listening"),
        _ => false,
    }
}

/// What one yes answers for the rest of the task, or until Live ends.
#[derive(Debug, Clone, PartialEq)]
pub enum Grant {
    /// Every link to this site, whatever window is in front.
    Site(String),
    /// This question again, in the same window.
    Again(String),
    /// Any text typed in the same window.
    Text,
}

/// The grant a question can give, if any. Only what the brain asks as a
/// precaution, because it cannot tell what has focus: a question it asks for
/// a risk it saw (send, pay, delete), one that names a button, and a password
/// field are asked every time. A text with an escape can hold a line break,
/// which presses Return. Return itself only in an `app` (the program in
/// front) where it cannot send: elsewhere each one may be another message.
pub fn grant(summary: &str, app: &str) -> Option<Grant> {
    if let Some((host, _)) = summary.strip_prefix("Open ").and_then(|s| s.split_once(" (http")) {
        let plain = !host.is_empty() && !host.contains(char::is_whitespace);
        return plain.then(|| Grant::Site(host.strip_prefix("www.").unwrap_or(host).into()));
    }
    let text = summary
        .strip_prefix("type \"")
        .and_then(|s| s.strip_suffix("\" (the focused element is unknown)"));
    if let Some(text) = text {
        return (!text.contains(['\\', '\n', '\r', '\t'])).then_some(Grant::Text);
    }
    let again = ["press return", "press enter"].iter().any(|key| {
        summary
            .strip_prefix(key)
            .is_some_and(|s| s.starts_with(" (the focused element is "))
    });
    let app = app.rsplit('\\').next().unwrap_or_default().to_lowercase();
    let again = again
        && match app.as_str() {
            // Their own questions (save, delete) are other windows.
            "excel.exe" | "calculatorapp.exe" | "soffice.bin" => true,
            // Notepad asks inside its window: only when a text has focus.
            "winword.exe" | "notepad.exe" => summary.ends_with(", where Return may send)"),
            _ => false,
        };
    again.then(|| Grant::Again(summary.into()))
}

/// How long a confirmation waits, as the macOS app: the brain's countdown,
/// at most the person's limit; an unusable value takes the limit, then 10 s.
pub fn confirm_wait(requested: f64, limit: f64) -> f64 {
    let cap = if limit.is_finite() && limit > 0.0 { limit } else { 10.0 };
    let asked = if requested.is_finite() && requested > 0.0 {
        requested
    } else {
        cap
    };
    asked.min(cap)
}

/// The countdown pill's text.
pub fn countdown_text(summary: &str, left: f64) -> String {
    let left = left.ceil().max(0.0) as u64;
    // Two texts: what it asks about can hold any words.
    let choice = format!("in {left} s. Choose Now to do it; otherwise Freefall does not.");
    format!("{} {}", tr(summary), tr(&choice))
}

/// The environment variable a model's key goes in, as the brain reads it
/// (`config.py`'s DEFAULT_KEY_ENVS); None for models that need no key.
pub fn key_env(model: &str) -> Option<&'static str> {
    match model.split(':').next().unwrap_or_default() {
        // The plan needs no key and covers no audio: the key is for speech.
        "openai" | "openai-realtime" | "chatgpt-plan" => Some("OPENAI_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "gemini" | "gemini-live" | "gemini-computer-use" => Some("GEMINI_API_KEY"),
        "openrouter" => Some("OPENROUTER_API_KEY"),
        "deepseek" => Some("DEEPSEEK_API_KEY"),
        _ => None,
    }
}

/// The saved keys handed to the brain this app starts: the model's, and an
/// OpenAI key for push-to-talk speech, as the Mac app does
/// (BrainLaunch.brainKeyAccounts).
pub fn brain_key_envs(model: &str) -> Vec<&'static str> {
    let mut envs: Vec<&'static str> = key_env(model).into_iter().collect();
    if !envs.contains(&"OPENAI_API_KEY") {
        envs.push("OPENAI_API_KEY");
    }
    envs
}

/// Taskbars, the notification area, the desktop and Start/Search: never the
/// app a task is about (a tray click puts the taskbar in front).
pub fn shell_surface(class: &str) -> bool {
    matches!(
        class,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "Progman"
            | "WorkerW"
            | "Windows.UI.Core.CoreWindow"
    )
}

/// The modes the window offers; Drive only after the person allowed it.
pub fn modes(drive_allowed: bool) -> Vec<Mode> {
    let mut m = vec![Mode::DryRun, Mode::Background, Mode::Guide];
    if drive_allowed {
        m.push(Mode::Drive);
    }
    m
}

/// The mode's button, and what it does.
pub fn mode_name(m: Mode) -> (&'static str, &'static str) {
    match m {
        Mode::DryRun => ("Dry-run", "Plans only: nothing is clicked or typed."),
        Mode::Background => ("Background", "Works in one app with its own pointer; yours stays free."),
        Mode::Guide => ("Guide", "Explains and points, never acts."),
        Mode::Drive => ("Drive", "Uses your real mouse and keyboard. Touch them to pause it."),
    }
}

/// How a history line reads at a glance (its words say the same).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tone {
    Ask,
    Good,
    Bad,
    Plain,
}

pub fn tone(line: &str) -> Tone {
    if line.starts_with("> ") {
        Tone::Ask
    } else if line.starts_with("Done: ") {
        Tone::Good
    } else if [
        "Error: ",
        "Stopped",
        "Blocked: ",
        "Not verified: ",
        "Partly done: ",
        "Waiting for you: ",
    ]
    .iter()
    .any(|s| line.starts_with(s))
    {
        Tone::Bad
    } else {
        Tone::Plain
    }
}

/// What the log says of news for the window; None: nothing new, or too much.
/// `journal` takes out what is private.
pub fn logged(m: &ToUi) -> Option<(&'static str, String)> {
    let app = |s: String| Some(("app", s));
    match m {
        ToUi::Status(s) => app(format!("status: {s}")),
        ToUi::Line(s) | ToUi::Note(s) if s.is_empty() => None,
        ToUi::Line(s) | ToUi::Note(s) => app(s.clone()),
        ToUi::MicOn => Some(("voice", "the microphone records".into())),
        ToUi::Halted(why) => app(format!("halted: {why}")),
        ToUi::Say(s) => app(format!("says: {s}")),
        ToUi::Confirm { summary, seconds, .. } => app(format!("asks ({seconds:.0} s): {summary}")),
        ToUi::Held(h) => app(format!("on hold: {h:?}")),
        ToUi::Idle => app("idle".into()),
        ToUi::Point(..) | ToUi::Ink(_) | ToUi::Finished(_) => None, // the steps are logged where they run
        ToUi::Live(Live::On) => app("Live is on".into()),
        ToUi::Live(Live::Off(why)) => app(format!("Live is off: {}", why.as_deref().unwrap_or("asked"))),
        ToUi::Live(Live::Text { done: false, .. }) => None,
        ToUi::Live(Live::Text { mine, text, .. }) => {
            Some(("voice", format!("{}: {text}", if *mine { "heard" } else { "answers" })))
        }
        ToUi::Live(Live::Muted(on)) => app(format!("microphone {}", if *on { "off" } else { "on" })),
        ToUi::Live(Live::Cost(_, refused)) => refused.as_ref().and_then(|r| app(format!("Live: OpenAI said {r}"))),
        ToUi::Update(Err(e)) => app(format!("update: {e}")),
        ToUi::Update(Ok(u)) => app(format!("update: {:?}", u.as_ref().map(|u| &u.version))),
        ToUi::Voice(_, Ok(100)) => app("voice for this PC: ready".into()),
        ToUi::Voice(_, Ok(_)) => None,
        ToUi::Voice(_, Err(_)) => app("voice for this PC: failed".into()),
        ToUi::Plan(action, r) => app(format!("ChatGPT {action}: {}", r.as_ref().err().map_or("ok", |e| e))),
    }
}

/// The same for what the person asks.
pub fn asked(m: &ToWorker) -> Option<String> {
    match m {
        ToWorker::Task(text) => Some(format!("asks: {text}")),
        ToWorker::Pause => Some("holds the task".into()),
        ToWorker::Resume => Some("goes on".into()),
        ToWorker::Stop => Some("stops".into()),
        ToWorker::Mode(m) => Some(format!("mode {m:?}")),
        ToWorker::Live(left) => Some(if left.is_some() { "starts Live" } else { "ends Live" }.into()),
        ToWorker::Reconfigure(_) => Some("changed the settings".into()),
        ToWorker::Quit => Some("quits".into()),
        // Logged when the keys go up: its last sound leaves a little later.
        ToWorker::Audio(_) | ToWorker::AudioEnd(_) | ToWorker::Target(_) => None,
    }
}

/// The microphone in the log: how long its sound waited to leave, and how
/// loud it is, so that a delay or a deaf microphone can be told apart.
#[derive(Default)]
pub struct Sound {
    bytes: usize,
    loudest: u32,
}

impl Sound {
    const MS: usize = 48; // bytes of a millisecond

    pub fn sent(&mut self, pcm: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        let waited = pcm.len() / Self::MS;
        if waited >= 300 {
            lines.push(format!("sound waited {waited} ms before it left"));
        }
        self.bytes += pcm.len();
        self.loudest = self.loudest.max(peak(pcm) as u32);
        if self.bytes >= 10_000 * Self::MS {
            lines.extend(self.end());
        }
        lines
    }

    /// The recording ended, or ten seconds of it did.
    pub fn end(&mut self) -> Option<String> {
        let Sound { bytes, loudest } = std::mem::take(self);
        (bytes > 0).then(|| {
            let seconds = bytes as f64 / 48_000.0;
            format!("microphone: {seconds:.1} s, loudest {:.1} %", loudest as f64 / 327.68)
        })
    }
}

/// What was said before Live is connected: the last 30 seconds of it, given
/// out in pieces of at most a second.
#[derive(Default)]
pub struct Early(Vec<u8>);

impl Early {
    const SECOND: usize = 48_000;

    pub fn push(&mut self, pcm: &[u8]) {
        self.0.extend_from_slice(pcm);
        let over = self.0.len().saturating_sub(30 * Self::SECOND);
        self.0.drain(..over);
    }

    pub fn take(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.0)
            .chunks(Self::SECOND)
            .map(<[u8]>::to_vec)
            .collect()
    }
}

/// `first`, with the microphone sound waiting behind it (`next`), at most a
/// second at once; and the message that comes after, if one was taken.
///
/// Windows gives 10 ms of sound at a time, but a turn of the worker's loop
/// takes 16 ms there even with nothing to do (the shortest wait of Windows):
/// one piece a turn, the voice arrived later and later.
pub fn merged(first: ToWorker, mut next: impl FnMut() -> Option<ToWorker>) -> (ToWorker, Option<ToWorker>) {
    const SECOND: usize = 48_000;
    let mut first = first;
    loop {
        if !matches!(&first, ToWorker::Audio(pcm) if pcm.len() < SECOND) {
            return (first, None);
        }
        match (&mut first, next()) {
            (ToWorker::Audio(pcm), Some(ToWorker::Audio(more))) => pcm.extend(more),
            (_, other) => return (first, other),
        }
    }
}

#[cfg(test)]
mod tests {
    /// Three seconds of microphone, 10 ms at a time, through the shortest wait
    /// of the worker's loop: how late the last piece leaves.
    fn lateness(merge: bool) -> std::time::Duration {
        use std::time::{Duration, Instant};
        let (tx, rx) = std::sync::mpsc::channel();
        let from = Instant::now();
        let mic = std::thread::spawn(move || {
            for i in 1..=300u32 {
                std::thread::sleep((Duration::from_millis(10) * i).saturating_sub(from.elapsed()));
                tx.send(ToWorker::Audio(vec![0; 480])).unwrap();
            }
        });
        let (_quiet, brain) = std::sync::mpsc::channel::<()>();
        let (mut sent, mut pending) = (0, None);
        while sent < 300 * 480 {
            let mut msg = pending.take().or_else(|| rx.try_recv().ok());
            if merge && let Some(m) = msg {
                let (m, next) = merged(m, || rx.try_recv().ok());
                (msg, pending) = (Some(m), next);
            }
            if let Some(ToWorker::Audio(pcm)) = msg {
                sent += pcm.len();
            }
            let _ = brain.recv_timeout(Duration::from_millis(1));
        }
        mic.join().unwrap();
        from.elapsed().saturating_sub(Duration::from_secs(3))
    }

    #[test]
    fn the_microphone_never_falls_behind() {
        let before = std::thread::spawn(|| lateness(false));
        let all = lateness(true);
        let one = before.join().unwrap();
        println!("after 3 s of speech: one piece a turn {one:?} late, merged {all:?} late");
        assert!(all < std::time::Duration::from_millis(300), "{all:?}");
    }

    #[test]
    fn the_log_tells_a_late_microphone_from_a_deaf_one() {
        let mut s = Sound::default();
        assert!(s.sent(&[0; 4_800]).is_empty(), "100 ms is no delay");
        assert_eq!(s.sent(&[0; 24_000]), ["sound waited 500 ms before it left"]);
        assert_eq!(s.end().unwrap(), "microphone: 0.6 s, loudest 0.0 %");
        assert_eq!(s.end(), None);
        let lines: Vec<_> = (0..100).flat_map(|_| s.sent(&[0, 64].repeat(2_400))).collect();
        assert_eq!(lines, ["microphone: 10.0 s, loudest 50.0 %"]);
        let (reply, _) = std::sync::mpsc::channel();
        let ask = ToUi::Confirm {
            summary: "type \"my secret\"".into(),
            seconds: 9.0,
            reply,
        };
        assert_eq!(logged(&ask).unwrap().1, "asks (9 s): type \"my secret\"");
    }

    #[test]
    fn waiting_sound_leaves_at_once_and_in_order() {
        let run = |rest: Vec<ToWorker>| {
            let mut rest = rest.into_iter();
            merged(ToWorker::Audio(vec![1, 1]), || rest.next())
        };
        let (m, next) = run(vec![ToWorker::Audio(vec![2, 2]), ToWorker::Stop]);
        assert!(matches!(m, ToWorker::Audio(p) if p == [1, 1, 2, 2]));
        assert!(matches!(next, Some(ToWorker::Stop)), "nothing taken is lost");
        let (m, _) = merged(ToWorker::Audio(vec![0; 480]), || Some(ToWorker::Audio(vec![0; 480])));
        assert!(matches!(m, ToWorker::Audio(p) if p.len() == 48_000), "a second at most");
        assert!(matches!(merged(ToWorker::Stop, || panic!()), (ToWorker::Stop, None)));
    }

    #[test]
    fn words_said_while_live_connects_are_kept_in_order() {
        let mut e = Early::default();
        (0..150u8).for_each(|n| e.push(&[n; 960])); // 3 s, 20 ms at a time
        let pieces = e.take();
        assert!(pieces.iter().all(|p| p.len() <= 48_000));
        assert_eq!(pieces.concat(), (0..150u8).flat_map(|n| [n; 960]).collect::<Vec<_>>());
        assert!(e.take().is_empty()); // given out once
        (0..40u8).for_each(|n| e.push(&[n; 48_000]));
        let kept = e.take();
        assert_eq!((kept.len(), kept[0][0], kept[29][0]), (30, 10, 39)); // never without end
    }

    #[test]
    fn the_loudest_sample_is_found_whatever_its_sign() {
        assert_eq!(peak(&[]), 0);
        assert_eq!(peak(&[1, 0, 0x00, 0x80, 2, 0]), 32768);
    }

    #[test]
    fn the_brain_gets_the_models_key_and_an_openai_key_for_speech() {
        assert_eq!(
            brain_key_envs("gemini:gemini-3.5-flash"),
            ["GEMINI_API_KEY", "OPENAI_API_KEY"]
        );
        assert_eq!(brain_key_envs("openai:gpt-6"), ["OPENAI_API_KEY"]);
        assert_eq!(brain_key_envs("fake:demo"), ["OPENAI_API_KEY"]);
    }

    #[test]
    fn the_taskbar_and_desktop_are_never_the_front_app() {
        for class in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "Progman",
            "WorkerW",
            "Windows.UI.Core.CoreWindow",
        ] {
            assert!(shell_surface(class), "{class}");
        }
        for class in [
            "Notepad",
            "ApplicationFrameWindow",
            "Chrome_WidgetWin_1",
            "CabinetWClass",
        ] {
            assert!(!shell_surface(class), "{class}");
        }
    }

    use super::*;
    use freefall_client_core::protocol::{ErrorEvent, LabelUpdated, Say, TaskUpdated};

    #[test]
    fn the_window_shows_labels_replies_errors_and_task_ends() {
        let label = BrainEvent::Label(LabelUpdated {
            label: "Thinking".into(),
            detail: None,
        });
        assert!(matches!(describe(&label), Some(ToUi::Status(s)) if s == "Thinking"));
        let say = BrainEvent::Say(Say { text: "Hi".into() });
        assert!(matches!(describe(&say), Some(ToUi::Say(s)) if s == "Hi"));
        let err = BrainEvent::Error(ErrorEvent {
            code: "audio".into(),
            message: "No speech heard".into(),
            speech_fallback: None,
        });
        assert!(matches!(describe(&err), Some(ToUi::Line(s)) if s == "Error: No speech heard"));
        let task = |state: &str| {
            BrainEvent::TaskUpdated(TaskUpdated {
                task_id: serde_json::json!(1),
                state: state.into(),
                title: "Search".into(),
                notes: serde_json::json!([]),
            })
        };
        assert!(matches!(describe(&task("done")), Some(ToUi::Line(s)) if s == "Done: Search"));
        assert!(describe(&task("running")).is_none());
        assert!(task_ended(&task("done"), 1, true) && task_ended(&task("stopped"), 1, true));
        assert!(!task_ended(&task("running"), 3, true));
        let ready = BrainEvent::Label(LabelUpdated {
            label: "Listening".into(),
            detail: None,
        });
        assert!(task_ended(&ready, 3, true));
        // Seen with 0.3.70: the greeting ended the first task of each session
        // here, so the planner worked on one old picture until its end.
        assert!(!task_ended(&ready, 1, false));
        assert!(!task_ended(&label, 3, true), "Thinking is still working");
        assert!(task_ended(&err, 1, false), "no key: nothing started");
        assert!(!task_ended(&err, 3, true), "a word not heard leaves the task running");
    }

    #[test]
    fn a_task_that_did_not_end_as_done_says_how_it_ended() {
        for (note, line) in [
            ("", "Stopped: Search"),
            ("Not verified: the digits are in", "Not verified: the digits are in"),
            ("Partly done: a. Not on screen: b.", "Partly done: a. Not on screen: b."),
            ("Waiting for you: which one?", "Waiting for you: which one?"),
            ("Answer: I cannot do that.", "Answer: I cannot do that."),
            (
                "Stopped. Last step sent: typed text",
                "Stopped. Last step sent: typed text",
            ),
            (
                "Task stopped: command failed or denied: click",
                "Stopped: command failed or denied: click",
            ),
            ("Task exceeded its time limit", "Blocked: Task exceeded its time limit"),
            (
                "Stopped: the same actions kept repeating",
                "Blocked: the same actions kept repeating",
            ),
        ] {
            let data = serde_json::json!({"task_id": 1, "state": "stopped", "title": "Search", "origin": "user",
                "notes": if note.is_empty() { vec![] } else { vec!["expect: b", note] }});
            let end = BrainEvent::TaskUpdated(serde_json::from_value(data).unwrap());
            let tone_of = if line.starts_with("Answer: ") {
                Tone::Plain
            } else {
                Tone::Bad
            };
            assert!(matches!(describe(&end), Some(ToUi::Line(s)) if s == line && tone(&s) == tone_of));
        }
        let err = |code: &str| {
            describe(&BrainEvent::Error(ErrorEvent {
                code: code.into(),
                message: "x".into(),
                speech_fallback: None,
            }))
        };
        assert!(err("unverified").is_none() && err("partial").is_none());
        assert!(err("audio").is_some() && err("instant").is_some());
    }

    #[test]
    fn a_confirmation_waits_like_the_mac_app_and_says_what_happens_at_zero() {
        assert_eq!(confirm_wait(30.0, 3.0), 3.0);
        assert_eq!(confirm_wait(2.0, 3.0), 2.0);
        assert_eq!(confirm_wait(f64::NAN, 3.0), 3.0);
        assert_eq!(confirm_wait(0.0, 0.0), 10.0);
        let t = countdown_text("Press Search", 2.2);
        assert!(t.starts_with("Press Search in 3 s"), "{t}");
        assert!(t.contains("otherwise Freefall does not"), "{t}");
    }

    #[test]
    fn every_listed_model_has_a_known_key_or_needs_none() {
        for m in MODELS {
            assert!(m.contains(':'), "{m}");
            assert!(key_env(m).is_some() || m.starts_with("fake:"), "{m}");
        }
        assert!(
            MODELS.contains(&Settings::default().model.as_str()),
            "the first-run model is listed"
        );
    }

    #[test]
    fn the_chatgpt_sign_in_is_read_and_picks_a_model() {
        let p = Plan::outcome(
            true,
            "signed_in=true\r\naccount=a=b@c.d\r\nmodel=gpt-x\r\nmodel=gpt-6-luna\r\n",
            "",
        )
        .unwrap();
        assert!(p.signed_in && p.account == "a=b@c.d" && p.note.is_empty());
        assert_eq!(p.list()[..2], ["chatgpt-plan:gpt-x", "chatgpt-plan:gpt-6-luna"]);
        assert_eq!(p.list().len(), 2 + MODELS.len());
        assert_eq!(p.pick("fake:demo").as_deref(), Some("chatgpt-plan:gpt-6-luna"));
        assert_eq!(p.pick("openai:gpt-x").as_deref(), Some("chatgpt-plan:gpt-x"));
        assert_eq!(p.pick("chatgpt-plan:gpt-x").as_deref(), Some("chatgpt-plan:gpt-x"));
        assert_eq!(Plan::parse("signed_in=false\n"), Plan::default());
        assert_eq!(Plan::default().pick("openai:gpt-x"), None);
        let failed = Plan::outcome(false, "", "Traceback\nerror: no answer\n");
        assert_eq!(failed, Err("no answer".into()));
        assert!(Plan::outcome(false, "", "").unwrap_err().contains("cancelled"));
        assert_eq!(provider_name("chatgpt-plan:gpt-x"), "OpenAI");
    }

    #[test]
    fn keys_go_in_the_variable_the_brain_reads() {
        assert_eq!(
            key_env("openrouter:google/gemini-3.1-flash-lite"),
            Some("OPENROUTER_API_KEY")
        );
        assert_eq!(key_env("anthropic:claude-haiku-5-5"), Some("ANTHROPIC_API_KEY"));
        assert_eq!(key_env("fake:demo"), None);
        assert_eq!(key_env("ollama:llama4"), None, "local models need no key");
    }

    #[test]
    fn settings_round_trip_and_never_start_in_drive_unless_allowed() {
        let s = Settings {
            model: "openrouter:google/gemini-3.1-flash-lite".into(),
            mode: Mode::Guide,
            drive_allowed: true,
            speak: true,
            private: "notepad".into(),
            disclosed_to: Some("OpenRouter".into()),
            instructions: "Use Firefox.\nmode=drive C:\\new".into(),
            pointer: PointerSpeed::Slow,
            language: "fr".into(),
            live_minutes: 60,
            live_day: "2026-12-22".into(),
            live_used: 90,
            plan_told: true,
            talk_keys: "Ctrl+Shift+F9".into(),
            update_check: false,
            update_day: "2026-12-24".into(),
            update_to: "0.3.99".into(),
            local_voice: false,
            voice_asked: true,
            voice_told: true,
        };
        assert_eq!(Settings::parse(&s.format()), s);
        assert_eq!(Settings::parse(""), Settings::default());
        for (speed, name) in POINTER_SPEEDS {
            assert_eq!(format!("{speed:?}"), name, "saved as it is listed");
        }
        assert_eq!((language_of(0x040C), language_of(0x0C0C)), ("fr", "fr"));
        assert_eq!(language_of(0x0407), "auto", "German is not listed");
        let sneaky = Settings::parse("mode=drive\ndrive_allowed=false\n");
        assert_eq!(sneaky.mode, Mode::DryRun, "Drive needs its own consent");
        assert!(!s.needs_disclosure(false));
        assert!(s.needs_disclosure(true), "voice to OpenAI is asked about too");
        assert_eq!(s.audience(true), "OpenRouter, and OpenAI for your voice");
        let mut here = Settings {
            local_voice: true,
            ..s.clone()
        };
        assert_eq!(Settings::parse(&here.format()), here);
        assert!(
            !here.needs_disclosure(true),
            "the voice goes nowhere: they agreed to more"
        );
        here.disclosed_to = None;
        assert!(here.needs_disclosure(false));
        let told = disclosure(&here.audience(true));
        assert!(told.contains("to OpenRouter, while") && told.contains("voice stays on this PC"));
        here.disclosed_to = Some(here.audience(true));
        here.local_voice = false;
        assert!(here.needs_disclosure(true), "OpenAI's voice again is asked about");
        let other = Settings {
            model: "openai:gpt-6".into(),
            ..s
        };
        assert!(other.needs_disclosure(false), "a new provider is asked again");
        assert_eq!(other.audience(true), "OpenAI", "named once when it gets everything");
        assert!(disclosure("OpenAI").contains("your screen, your voice"));
    }

    #[test]
    fn the_download_of_the_voice_says_how_far_it_is() {
        assert_eq!(voice_news("progress 0.42"), Some(Ok(42)));
        assert_eq!(voice_news("progress 1.00"), Some(Ok(99)), "not ready before it says so");
        assert_eq!(voice_news("ready"), Some(Ok(100)));
        assert_eq!(voice_news("error no room"), Some(Err("no room".into())));
        assert_eq!(voice_news("Traceback"), None);
    }

    #[test]
    fn background_works_in_the_private_app_or_the_app_in_front() {
        let mut s = Settings {
            mode: Mode::Background,
            ..Settings::default()
        };
        assert_eq!(choose_target(&s, Some(7)), TargetChoice::Front(7));
        assert_eq!(choose_target(&s, None), TargetChoice::Missing);
        s.private = " notepad ".into();
        assert_eq!(
            choose_target(&s, Some(7)),
            TargetChoice::Named("notepad".into()),
            "Private wins"
        );
        s.private.clear();
        s.mode = Mode::DryRun;
        assert_eq!(
            choose_target(&s, Some(7)),
            TargetChoice::None,
            "full screen outside Background"
        );
        assert_eq!(app_name(r"C:\Windows\System32\notepad.exe"), "notepad");
        assert_eq!(app_name("Calc.EXE"), "Calc");
    }

    #[test]
    fn the_icon_is_a_round_opaque_disc_on_a_clear_square() {
        let px = icon_pixels(32);
        assert_eq!(px.len(), 32 * 32);
        let alpha = |x: usize, y: usize| px[y * 32 + x] >> 24;
        assert_eq!(alpha(0, 0), 0, "corners are clear");
        assert_eq!(alpha(16, 16), 255);
        assert_eq!(px[16 * 32 + 16] & 0x00FF_FFFF, 0x00FF_FFFF, "a white dot in the middle");
        assert_eq!(px[16 * 32 + 4] & 0x00FF_FFFF, 0x003B_8AF5, "Freefall blue around it");
    }

    #[test]
    fn guide_ink_lands_where_the_frame_pixels_are_on_screen() {
        // A 960x540 frame of a 1920x1080 display whose origin is (100, 0).
        let m = Mapping {
            region: [100.0, 0.0, 1920.0, 1080.0],
            frame: [960, 540],
        };
        assert_eq!(
            ink("circle 10 20 5", &m),
            Some(Ink::Circle {
                center: [121.0, 41.0],
                radius: 10.0
            })
        );
        assert_eq!(
            ink("arrow 0 0 10 0", &m),
            Some(Ink::Arrow {
                from: [101.0, 1.0],
                to: [121.0, 1.0]
            })
        );
        assert_eq!(
            ink("highlight 10 20 30 40", &m),
            Some(Ink::Highlight {
                rect: [121.0, 41.0, 60.0, 80.0]
            })
        );
        assert_eq!(ink("clear", &m), Some(Ink::Clear));
        for not_ink in [
            "click 10 20",
            "circle 10 20 0",
            "circle 5000 20 5",
            "box 1 2 3 4",
            "say \"circle 1 2 3\"",
        ] {
            assert_eq!(ink(not_ink, &m), None, "{not_ink}");
        }
    }

    #[test]
    fn history_lines_have_a_tone() {
        assert_eq!(tone("> open notepad"), Tone::Ask);
        assert_eq!(tone("Done: x"), Tone::Good);
        assert_eq!(tone("Stopped: Esc pressed twice"), Tone::Bad);
        for (summary, may) in [
            ("press return (the focused element is unknown)", true),
            (
                "press enter (the focused element is document \"Book1\", where Return may send)",
                true,
            ),
            ("press return", false),
            ("press return (button \"Send\")", false),
            ("press space (button \"Delete selected\")", false),
            ("press shift+delete (the focused element is unknown)", false),
            ("Open https://example.com", false),
            ("type \"press return (the focused element is \"", false),
            ("type \"two words\"", false), // asked for its risk
            (r#"type "yes\n" (the focused element is unknown)"#, false),
            (
                r#"type "two words" (the focused element is unknown) (held: cmd)"#,
                false,
            ),
            ("Type in a password field", false),
            ("Paste in a password field", false),
        ] {
            assert_eq!(grant(summary, r"C:\Office\EXCEL.EXE").is_some(), may, "{summary}");
            // S3: in a browser, a mail or a chat, each Return is asked.
            for app in ["chrome.exe", "olk.exe", "ms-teams.exe", ""] {
                let kept = grant(summary, app).is_some();
                assert!(!kept, "{summary} in {app}");
            }
        }
        let unknown = "press return (the focused element is unknown)";
        assert_eq!(
            grant(unknown, "notepad.exe"),
            None,
            "its save question is in its window"
        );
        let named = "press return (the focused element is document \"a.txt\", where Return may send)";
        assert!(grant(named, "Notepad.exe").is_some());
        let text = |t: &str| grant(&format!("type \"{t}\" (the focused element is unknown)"), "chrome.exe");
        assert_eq!(text("two words"), Some(Grant::Text));
        assert_eq!(text("two words"), text("three more words"));
        let site = |s: &str| grant(s, "");
        let youtube = Some(Grant::Site("youtube.com".into()));
        assert_eq!(
            site("Open www.youtube.com (https://www.youtube.com/results?search_query=a)"),
            youtube
        );
        assert_eq!(site("Open youtube.com (https://youtube.com/)"), youtube);
        assert_ne!(
            site("Open youtube.com.example.org (https://youtube.com.example.org/)"),
            youtube
        );
        let mut p = [0.0, 0.0];
        let steps = (1..).find(|_| {
            p = glide(p, [3840.0, -2160.0]);
            p == [3840.0, -2160.0]
        });
        assert!(steps.is_some_and(|n| n < 20), "{steps:?}");
        let took = std::time::Duration::from_millis(8300);
        assert!(matches!(timed(ToUi::Line("Stopped: x".into()), took), ToUi::Line(l) if l == "Stopped: x (8 s)"));
        assert!(matches!(timed(ToUi::Line("Done: x".into()), took), ToUi::Line(l) if l == "Done: x (8 s)"));
        assert_eq!(tone("Error: x"), Tone::Bad);
        assert_eq!(tone("Saved."), Tone::Plain);
    }

    #[test]
    fn the_chosen_talk_keys_are_tried_first() {
        assert_eq!(talk_order("Ctrl+Space"), [0, 1, 2]);
        assert_eq!(talk_order("Ctrl+Shift+Space"), [1, 0, 2]);
        assert_eq!(talk_order("Ctrl+Shift+F9"), [2, 0, 1]);
        assert_eq!(talk_order("Ctrl+X"), [0, 1, 2]);
        assert_eq!(Settings::parse("talk_keys=Ctrl+X").talk_keys, "Ctrl+Space");
        assert!(Settings::parse("").update_check, "on until turned off");
    }

    #[test]
    fn drive_is_offered_only_when_allowed() {
        assert!(!modes(false).contains(&Mode::Drive));
        assert_eq!(modes(true).last(), Some(&Mode::Drive));
        assert_eq!(
            modes(false)[0],
            Mode::DryRun,
            "the app default: it acts only once the person picks a mode that does"
        );
        assert_eq!(Settings::default().mode, Mode::DryRun);
    }

    #[test]
    fn live_ends_by_itself_and_is_told_to_the_window() {
        use std::time::Duration;
        let minute = Duration::from_secs(60);
        assert_eq!(live_over(minute, minute, 0.2), None);
        assert!(live_over(LIVE_QUIET, minute, 0.0).is_some_and(|w| w.contains("silence")));
        assert_eq!(
            live_over(Duration::ZERO, Duration::ZERO, 0.0).as_deref(),
            Some(LIVE_DAY_OVER)
        );
        assert!(live_over(Duration::ZERO, minute, LIVE_MAX_USD).is_some());

        let mut s = Settings::default();
        s.live_ran("2026-12-22".into(), minute * 29);
        s = Settings::parse(&s.format());
        assert_eq!(s.live_left("2026-12-22"), minute, "kept when Freefall restarts");
        s.live_ran("2026-12-22".into(), minute * 2);
        assert!(s.live_left("2026-12-22").is_zero());
        assert_eq!(s.live_left("2026-12-23"), minute * 30, "a new day starts at zero");
        assert_eq!(Settings::parse("live_minutes=99999").live_minutes, 30);
        let told = |kind: &str, data: serde_json::Value| {
            let text = serde_json::json!({"v": 1, "id": "1", "session": "s", "type": kind, "ts": 0.0, "data": data});
            describe(&BrainEvent::parse(&text.to_string()).unwrap())
        };
        let on = told("live.state", serde_json::json!({"on": true, "provider": "fake"}));
        assert!(matches!(on, Some(ToUi::Live(Live::On))));
        let off = told("live.state", serde_json::json!({"on": false, "error": "no key"}));
        assert!(matches!(off, Some(ToUi::Live(Live::Off(Some(e)))) if e == "no key"));
        let cost = told(
            "live.usage",
            serde_json::json!({"cost_usd": 0.5, "error": "insufficient_quota"}),
        );
        assert!(matches!(cost, Some(ToUi::Live(Live::Cost(_, Some(e)))) if e == "insufficient_quota"));
    }

    /// I3: what the old session still says never ends the new one.
    #[test]
    fn a_live_restarted_at_once_ignores_the_old_one() {
        let state = |on: bool, error: Option<&str>| LiveState {
            on,
            provider: None,
            fps: None,
            audio_rate: None,
            error: error.map(Into::into),
        };
        let follow = |starts: u32, news: &[(bool, Option<&str>)]| {
            let mut s = LiveStarts::default();
            (0..starts).for_each(|_| s.asked());
            news.iter().map(|(on, e)| s.news(&state(*on, *e))).collect::<Vec<_>>()
        };
        // Stopped while it connects, then started again.
        assert_eq!(
            follow(2, &[(true, None), (false, None), (true, None)]),
            [false, false, true]
        );
        // The first never came up; the second does.
        assert_eq!(follow(2, &[(false, Some("no key")), (true, None)]), [false, true]);
        // Stopped once on, then started again.
        assert_eq!(
            follow(1, &[(false, None), (true, None), (false, None)]),
            [false, true, true]
        );
        assert_eq!(follow(1, &[(false, Some("no key"))]), [true]);
    }
}
