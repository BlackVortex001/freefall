//! The app's log: what happened and when, to find out why something was slow
//! or failed. `%LOCALAPPDATA%\Freefall\logs\freefall.log`, on this computer
//! only: nothing sends it. It has the requests, the replies and the errors, as
//! the window shows them, but no sound, no picture, no typed text and no key.

use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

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
        let skip = all.lines().count().saturating_sub(lines);
        all.lines().skip(skip).flat_map(|l| [l, "\r\n"]).collect()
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

/// One line: the time, who says it (`app`, `brain`, `voice`...), and what.
pub fn note(who: &str, what: &str) {
    if let Some(j) = journal().as_mut() {
        let what = without_keys(what.trim_end()).replace('\n', "\n    ");
        j.write(&format!("{} {who}: {what}\n", now()), FULL);
    }
}

/// Where the log is, and its last lines.
pub fn tail(lines: usize) -> Option<(PathBuf, String)> {
    journal().as_ref().map(|j| (j.path.clone(), j.tail(lines)))
}

/// A command or a question without the text it types: that can be private.
pub fn untyped(line: &str) -> &str {
    line.split('"').next().unwrap_or_default().trim_end()
}

/// `text` with what looks like an API key taken out.
fn without_keys(text: &str) -> Cow<'_, str> {
    let mut out = Cow::Borrowed(text);
    for start in ["sk-", "gsk_", "AIza", "Bearer "] {
        let mut from = 0;
        while let Some(at) = out[from..].find(start).map(|i| i + from) {
            let secret = at + start.len();
            let len = out[secret..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-_*.".contains(c)))
                .unwrap_or(out.len() - secret);
            // Not the end of a word such as "task-".
            if len >= 12 {
                out.to_mut().replace_range(secret..secret + len, "[key]");
            }
            from = secret;
        }
    }
    out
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
            j.write(&format!("line {i}\n"), 14); // two lines fill it
        }
        assert_eq!(fs::read_to_string(dir.join("freefall.log")).unwrap(), "line 4\n");
        assert_eq!(j.tail(2), "line 3\r\nline 4\r\n");
        assert_eq!(j.tail(9), "line 2\r\nline 3\r\nline 4\r\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keys_and_typed_text_stay_out() {
        assert_eq!(
            without_keys("bad key sk-proj-abcd1234efgh, task-list, Bearer abcdefghijklmnop."),
            "bad key sk-[key], task-list, Bearer [key]"
        );
        assert_eq!(untyped(r#"type "my secret""#), "type");
    }
}
