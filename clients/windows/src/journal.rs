//! The app's log: what happened and when, to find out why something was slow
//! or failed. `%LOCALAPPDATA%\Freefall\logs\freefall.log`, on this computer
//! only: nothing sends it. It can be shared as it is: every line goes through
//! `shareable`, which keeps the times, the kinds of steps, the outcomes and the
//! known error codes, and of any other text only its length.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

/// Then it becomes `freefall.old.log` and a new one begins.
const FULL: u64 = 1 << 20;

struct Journal {
    path: PathBuf,
    file: File,
    size: u64,
}

impl Journal {
    fn open(path: PathBuf) -> std::io::Result<Self> {
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Journal { path, file, size })
    }

    fn write(&mut self, line: &str, full: u64) {
        if self.size >= full {
            // Windows renames no open file: this handle allows it (FILE_SHARE_DELETE).
            let _ = fs::rename(&self.path, self.path.with_extension("old.log"));
            if let Ok(new) = Journal::open(self.path.clone()) {
                *self = new;
            }
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.size += line.len() as u64;
        }
    }

    /// The last `lines` lines, also from the file before.
    fn tail(&self, lines: usize) -> String {
        let read = |p: &Path| fs::read(p).map_or(String::new(), |b| String::from_utf8_lossy(&b).into_owned());
        let all = read(&self.path.with_extension("old.log")) + &read(&self.path);
        // A version before this one wrote the requests and the replies too.
        let all: Vec<String> = all.lines().filter_map(filtered).collect();
        let skip = all.len().saturating_sub(lines);
        all[skip..].iter().flat_map(|l| [l, "\r\n"]).collect()
    }
}

static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);

fn journal() -> MutexGuard<'static, Option<Journal>> {
    JOURNAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start the log in `dir`. Before that, and when it fails, nothing is written.
pub fn start(dir: &Path) {
    *journal() = Journal::open(dir.join("freefall.log")).ok();
}

/// One line: the time, the seconds since the app started, who says it (`app`,
/// `brain`, `voice`...), and what. The seconds are for measuring: the clock
/// of the computer can be set meanwhile.
pub fn note(who: &str, what: &str) {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    if let Some(j) = journal().as_mut() {
        let up = START.elapsed().as_secs_f64();
        j.write(&format!("{} +{up:.3} {who}: {}\n", now(), shareable(who, what)), FULL);
    }
}

/// Where the log is, and its last lines.
pub fn tail(lines: usize) -> Option<(PathBuf, String)> {
    journal().as_ref().map(|j| (j.path.clone(), j.tail(lines)))
}

/// Lines kept whole. `#` is a number, `{w}` one of WORDS or CODES, `{m}` a model.
const LINES: &[&str] = &[
    "Freefall # started: {m}, {w}, private {w}, language {m}",
    "Live is on",
    "Live is off: asked",
    "ChatGPT {w}: ok",
    "a picture took # ms",
    "brain ready for Live in # ms",
    "c_# bad_command: interrupted by the user",
    "busy for # ms",
    "changed the settings",
    "closed",
    "ends Live",
    "cost: {w} {m}: # in, # out, $# estimated",
    "cost: {w} {m}: # in, # out, price unknown",
    "cost: {w} {m}: # s, $# estimated",
    "cost: {w} {m}: # s, price unknown",
    "cost: {w} {m}: # tokens, $# estimated",
    "cost: {w} {m}: # tokens, price unknown",
    "cost: {w} {m}: tokens unknown, price unknown",
    "voice for this PC: failed",
    "voice for this PC: ready",
    "goes on",
    "halted: Stopped: Esc pressed twice",
    "holds the task",
    "idle",
    "input blocked # ms after Esc",
    "let go of the talk keys",
    "live: connected in # ms",
    "live: end of speech, # s after the last loud sound",
    "live: ended after # s: # s of sound, # pictures, # calls (# failed), # cuts, # errors, # tokens",
    "live: slow line: a picture took # s to arrive",
    "live: slow line: the voice waited # ms",
    "live: target not found: picture # % black, unchanged for # s",
    "live: the model hears speech",
    "live: the reply was cut: speech came during it",
    "live: the words of the last speech never came",
    "live: # s of sound written in # s",
    "live: verdict: {w} in # ms",
    "live: {w}: {w} in # ms",
    "live: {w}: {w} in # ms, on a picture # ms old",
    "microphone {w}",
    "microphone: # s, loudest # %",
    "microphone: first sound after # ms",
    "microphone: found in # ms, opened in # ms, started in # ms",
    "mode {w}",
    "on hold: None",
    "on hold: Some(false)",
    "on hold: Some(true)",
    "push to talk: # s of sound transcribed in # s",
    "push to talk: # s of sound, transcribed while it was spoken",
    "quits",
    "shown in # ms",
    "sound waited # ms before it left",
    "starts Live",
    "status: Connecting to the brain",
    "status: On hold",
    "status: {w}",
    "stops",
    "task # timeout: paused too long",
    "task # timeout: time limit",
    "task # {w} in # s: # model turns, # steps",
    "the focus moved while the person was asked",
    "the microphone records",
    "update: None",
    "update: Some(\"#\")",
];

/// How a line may begin when the rest is free text; the longest first. The
/// second list holds what the person or the agent says: not even a code in it.
const HEADS: &[&str] = &[
    "brain error",
    "push to talk:",
    "provider warm-up skipped:",
    "refused live.start:",
    "refused run_task:",
    "released after a failed post:",
    "release failed:",
    "Live startup failed",
    "Live is off:",
    "Live: OpenAI said",
    "Live:",
    "ChatGPT",
    "Error:",
    "crashed:",
    "halted:",
    "no frame:",
    "on hold:",
    "status:",
    "task",
    "update:",
];
const PRIVATE_HEADS: &[&str] = &[
    "asks:",
    "asks",
    "heard:",
    "answers:",
    "says:",
    ">",
    "Done:",
    "Stopped:",
    "Blocked:",
    "Not verified",
    "Partly done",
    "Waiting for you",
    "Answer:",
    "confirm true",
    "confirm false",
    "open link true",
    "open link false",
];

const WORDS: &[&str] = &[
    // Modes, states and outcomes.
    "DryRun",
    "Background",
    "Drive",
    "Guide",
    "dry-run",
    "background",
    "drive",
    "guide",
    "on",
    "off",
    "auto",
    "en",
    "fr",
    "ok",
    "failed",
    "done",
    "stopped",
    "stop",
    "active",
    "asked",
    "running",
    "queued",
    "paused",
    "timeout",
    "error",
    "refused",
    "max_turns",
    "unverified",
    "partial",
    "blocked",
    "Thinking",
    "Working",
    "Listening",
    "Paused",
    "Speaking",
    "Stopped",
    "Ready",
    "login",
    "logout",
    "status",
    "models",
    // What a paid call was for.
    "live",
    "planning",
    "pointing",
    "transcription",
    "verification",
    // The steps and the tools of the voice.
    "act",
    "check",
    "click",
    "copy",
    "double",
    "double_click",
    "drag",
    "draw",
    "find",
    "focus",
    "hold",
    "inspect",
    "key",
    "mouse_left",
    "mouse_middle",
    "mouse_move",
    "mouse_right",
    "move",
    "open",
    "press",
    "right",
    "right_click",
    "say",
    "scroll",
    "scroll_to",
    "select",
    "set",
    "task",
    "type",
    "wait",
    "note",
];

/// The causes worth telling. src/freefall/redact.py `log_code` has the same.
const CODES: &[&str] = &[
    "400",
    "401",
    "403",
    "404",
    "408",
    "409",
    "413",
    "422",
    "429",
    "500",
    "502",
    "503",
    "504",
    "529",
    "HTTP",
    "background_focus",
    "bad_command",
    "bad_event",
    "bad_key",
    "dry_run_only",
    "element_disabled",
    "guide_mode",
    "missing_key",
    "no_frame_mapping",
    "no_target_app",
    "off_target_app",
    "off_target_window",
    "stale_target",
    "target_changed",
    "acting_lock",
    "agent_acting",
    "killswitch",
    "killed",
    "withdrawn",
    "secure_field",
    "user_input",
    "audio",
    "audio_busy",
    "audio_empty",
    "insufficient_quota",
    "invalid_api_key",
    "model_not_found",
    "rate_limit_exceeded",
    "context_length_exceeded",
    "session_expired",
    "RESOURCE_EXHAUSTED",
    "PERMISSION_DENIED",
    "UNAUTHENTICATED",
    "CERTIFICATE_VERIFY_FAILED",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "ANTHROPIC_API_KEY",
    "python-socks",
    "APIConnectionError",
    "APIStatusError",
    "APITimeoutError",
    "AssertionError",
    "AttributeError",
    "AuthenticationError",
    "BadRequestError",
    "CancelledError",
    "ConnectError",
    "ConnectTimeout",
    "ConnectionClosedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "FileNotFoundError",
    "HTTPStatusError",
    "IndexError",
    "InternalServerError",
    "InvalidProxy",
    "InvalidStatus",
    "KeyError",
    "NotFoundError",
    "OSError",
    "PermissionDeniedError",
    "PermissionError",
    "ProxyError",
    "RateLimitError",
    "ReadError",
    "ReadTimeout",
    "RuntimeError",
    "SSLCertVerificationError",
    "SSLError",
    "TimeoutError",
    "TypeError",
    "ValueError",
    "gaierror",
];

/// `what` as anybody may read it: a line of the app's own is kept, of another
/// one stay how it begins, the known error codes and its length. Doing it
/// twice changes nothing, so that old lines can go through it again.
fn shareable(who: &str, what: &str) -> String {
    let what = what.trim();
    if LINES.iter().any(|l| same(l, what)) {
        return what.into();
    }
    let begins = |h: &&&str| {
        what.strip_prefix(**h)
            .is_some_and(|r| r.is_empty() || h.ends_with(':') || r.starts_with([' ', ':']))
    };
    let mut codes = who != "person";
    let (mut kept, rest) = if who == "step" {
        // "c_12 type ..." or "c_12 bad_command: ...", or "c_12 done: the app".
        let (id, rest) = what.split_once(' ').unwrap_or((what, ""));
        let word = rest.split([' ', ':']).next().unwrap_or_default();
        if number(id.strip_prefix("c_").unwrap_or(id)) && (WORDS.contains(&word) || CODES.contains(&word)) {
            codes = CODES.contains(&word);
            (format!("{id} {word}"), &rest[word.len()..])
        } else {
            (String::new(), what)
        }
    } else if who == "task" {
        // "done #3: the request"
        codes = false;
        let (head, rest) = what.split_once(':').unwrap_or(("", what));
        let (state, id) = head.split_once(" #").unwrap_or((head, "0"));
        if WORDS.contains(&state) && number(id) {
            (format!("{head}:"), rest)
        } else {
            (String::new(), what)
        }
    } else if let Some(h) = PRIVATE_HEADS.iter().find(begins) {
        codes = false;
        (h.to_string(), &what[h.len()..])
    } else if let Some((a, b)) = what.split_once(": ").filter(|(a, _)| same("task # {w}", a)) {
        (format!("{a}:"), b)
    } else if let Some(h) = HEADS.iter().find(begins) {
        (h.to_string(), &what[h.len()..])
    } else {
        (String::new(), what)
    };
    let rest = rest.trim_start_matches([' ', ':']).trim_end();
    if rest.is_empty() {
        return kept;
    }
    let (before, size) = rest.rsplit_once('(').unwrap_or((rest, ""));
    let already = size.strip_suffix(" characters)").is_some_and(number)
        && before.split_whitespace().all(|w| codes && CODES.contains(&w))
        || codes && rest.split_whitespace().all(|w| CODES.contains(&w));
    let mut add = |s: &str| {
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(s);
    };
    if already {
        add(rest);
        return kept;
    }
    if codes {
        let mut told: Vec<&str> = Vec::new();
        for w in rest.split(|c: char| !(c.is_ascii_alphanumeric() || "_-".contains(c))) {
            if CODES.contains(&w) && !told.contains(&w) {
                told.push(w);
            }
        }
        told.iter().for_each(|w| add(w));
    }
    add(&format!("({} characters)", rest.chars().count()));
    kept
}

/// Digits, with dots between them.
fn number(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// Is `what` the line that `template` describes?
fn same(template: &str, what: &str) -> bool {
    let (mut t, mut w) = (template.split(' '), what.split(' '));
    loop {
        let (Some(t), Some(w)) = (t.next(), w.next()) else {
            return t.next().is_none() && w.next().is_none();
        };
        let slot = ["#", "{w}", "{m}"]
            .into_iter()
            .find_map(|s| t.split_once(s).map(|(a, b)| (s, a, b)));
        let Some((slot, before, after)) = slot else {
            if t != w {
                return false;
            }
            continue;
        };
        let Some(value) = w.strip_prefix(before).and_then(|w| w.strip_suffix(after)) else {
            return false;
        };
        let fits = match slot {
            "#" => number(value),
            "{w}" => WORDS.contains(&value) || CODES.contains(&value),
            _ => value.len() <= 60 && value.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c)),
        };
        if !fits {
            return false;
        }
    }
}

/// A line of the file, "date time who: what", without what an older version
/// wrote there. None: the rest of a request on several lines.
fn filtered(line: &str) -> Option<String> {
    let (date, rest) = line.split_once(' ')?;
    let (time, rest) = rest.split_once(' ')?;
    // " +12.345": not in the lines of an older version.
    let up = rest
        .split(' ')
        .next()
        .filter(|s| s.strip_prefix('+').is_some_and(number));
    let rest = up.map_or(rest, |u| rest[u.len()..].trim_start());
    let up = up.map_or(String::new(), |u| format!(" {u}"));
    let (who, what) = rest.split_once(' ').unwrap_or((rest, ""));
    let clock = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || "-:.".contains(c));
    let who = who.strip_suffix(':')?;
    let known = ["app", "brain", "voice", "person", "step", "task"].contains(&who);
    (known && clock(date) && clock(time)).then(|| format!("{date} {time}{up} {who}: {}", shareable(who, what)))
}

#[cfg(windows)]
fn now() -> String {
    // SAFETY: a plain read.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

#[cfg(not(windows))]
fn now() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    format!("{:.3}", t.unwrap_or_default().as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_starts_again_and_keeps_the_one_before() {
        let dir = std::env::temp_dir().join(format!("freefall-journal-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut j = Journal::open(dir.join("freefall.log")).unwrap();
        for i in 0..5 {
            j.write(&format!("2026-12-24 10:00:0{i}.000 app: idle\n"), 60); // two lines fill it
        }
        assert_eq!(
            fs::read_to_string(dir.join("freefall.log")).unwrap(),
            "2026-12-24 10:00:04.000 app: idle\n"
        );
        assert_eq!(j.tail(2).lines().count(), 2);
        assert!(j.tail(9).starts_with("2026-12-24 10:00:02.000"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// (who, what was to be written, what is)
    const CASES: &[(&str, &str, &str)] = &[
        ("person", "asks: MARKER timeout", "asks: (14 characters)"),
        ("voice", "answers: MARKER", "answers: (6 characters)"),
        ("voice", "heard: MARKER 401", "heard: (10 characters)"),
        ("step", "c_12 type \"MARKER\"", "c_12 type (8 characters)"),
        ("step", "c_12 open MARKER", "c_12 open (6 characters)"),
        ("step", "c_12 done: MARKER", "c_12 done (6 characters)"),
        ("step", "c_12 done", "c_12 done"),
        ("step", "c_12 bad_command: MARKER", "c_12 bad_command (6 characters)"),
        ("task", "stopped #3: MARKER", "stopped #3: (6 characters)"),
        ("task", "active #3: MARKER", "active #3: (6 characters)"),
        ("task", "done: MARKER", "done: (6 characters)"),
        (
            "app",
            "Error: HTTP 401 invalid_api_key: sk-MARKER at https://x.test/MARKER",
            "Error: HTTP 401 invalid_api_key (60 characters)",
        ),
        ("app", "status: MARKER", "status: (6 characters)"),
        ("app", "crashed: panicked at MARKER", "crashed: (18 characters)"),
        ("app", "Done: MARKER (8 s)", "Done: (12 characters)"),
        (
            "app",
            "Freefall 0.3.54 started: openai:gpt-6.1-terra, Drive, private \"MARKER\", language \"fr\"",
            "(85 characters)",
        ),
        (
            "brain",
            "  File \"MARKER.py\" ReadTimeout",
            "ReadTimeout (28 characters)",
        ),
        ("brain", "MARKER", "(6 characters)"),
        ("brain", "task 3 failed: ReadTimeout", "task 3 failed: ReadTimeout"),
        (
            "brain",
            "task 3 error: HTTP 429 MARKER",
            "task 3 error: HTTP 429 (15 characters)",
        ),
        ("app", "busy for MARKER ms", "(18 characters)"),
    ];

    #[test]
    fn only_times_kinds_and_codes_reach_the_log() {
        for (who, what, kept) in CASES {
            assert_eq!(shareable(who, what), *kept, "{what}");
            assert_eq!(shareable(who, kept), *kept, "again: {kept}");
        }
    }

    #[test]
    fn the_lines_that_measure_stay_whole() {
        for (who, line) in [
            (
                "app",
                "Freefall 0.3.70 started: openai:gpt-6.1-terra, Drive, private on, language fr",
            ),
            ("app", "status: Thinking"),
            ("app", "busy for 512 ms"),
            ("brain", "live: 2.4 s of sound written in 0.8 s"),
            ("app", "voice for this PC: ready"),
            ("person", "stops"),
            ("step", "c_000000000008 bad_command: interrupted by the user"),
            ("app", "on hold: Some(true)"),
            ("voice", "microphone: 1.5 s, loudest 12.5 %"),
            (
                "voice",
                "microphone: found in 3 ms, opened in 8400 ms, started in 12 ms",
            ),
            ("voice", "microphone: first sound after 20 ms"),
            ("app", "brain ready for Live in 1500 ms"),
            ("brain", "live: connected in 900 ms"),
            ("brain", "live: end of speech, 0.5 s after the last loud sound"),
            ("brain", "live: act: ok in 90 ms, on a picture 640 ms old"),
            (
                "brain",
                "live: target not found: picture 93 % black, unchanged for 4.2 s",
            ),
            ("brain", "task 3 done in 4.2 s: 2 model turns, 5 steps"),
            ("brain", "task 3 asked in 4.2 s: 2 model turns, 5 steps"),
            ("app", "shown in 12 ms"),
            ("app", "input blocked 9 ms after Esc"),
            ("brain", "cost: planning openai: 5200 in, 80 out, $0.005600 estimated"),
            ("brain", "cost: verification openai: tokens unknown, price unknown"),
            ("brain", "cost: transcription openai: 3.2 s, $0.000240 estimated"),
            ("brain", "cost: live openai: 21000 tokens, $0.090000 estimated"),
        ] {
            assert_eq!(shareable(who, line), line);
        }
    }

    #[test]
    fn the_copy_leaves_out_what_an_older_version_wrote() {
        let dir = std::env::temp_dir().join(format!("freefall-journal-old-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut j = Journal::open(dir.join("freefall.log")).unwrap();
        for (who, what, _) in CASES {
            j.write(
                &format!("2026-12-24 10:00:00.000 {who}: {what}\n    MARKER: more\n"),
                FULL,
            );
        }
        let copy = j.tail(400);
        assert!(!copy.contains("MARKER"), "{copy}");
        assert!(copy.contains("person: asks: (14 characters)\r\n") && copy.lines().count() == CASES.len());
        fs::remove_dir_all(&dir).unwrap();
    }
}
