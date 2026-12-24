//! Newer versions of the app: what `freefall update` answers, and when to ask.
//! Python finds, downloads and proves them (src/freefall/update.py); Windows
//! installs them after a click (`win/update.rs`). Pure.

use serde_json::Value;

/// A newer version, proved by its signature; `file` once it is downloaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub version: String,
    pub size: u64,
    pub sha256: String,
    pub file: Option<String>,
}

/// The installed version, from `BUILD` ("0.3.40 (abc1234)"). None: a build
/// that is no release, which never looks for updates.
pub fn installed(build: &str) -> Option<&str> {
    let v = build.split(' ').next()?;
    numbers(v).map(|_| v)
}

fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.split('.').map(|p| p.parse().ok());
    let n = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(n)
}

pub fn newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// What the command printed: a newer version, none, or why it failed.
pub fn answer(stdout: &str) -> Result<Option<Update>, String> {
    let odd = || "The update check gave no answer.".to_string();
    let v: Value = serde_json::from_str(stdout.trim()).map_err(|_| odd())?;
    let text = |v: &Value| v.as_str().map(str::to_string);
    match v["status"].as_str() {
        Some("available" | "downloaded") => Ok(Some(Update {
            version: text(&v["version"]).filter(|v| numbers(v).is_some()).ok_or_else(odd)?,
            size: v["asset"]["size"].as_u64().ok_or_else(odd)?,
            sha256: text(&v["asset"]["sha256"]).ok_or_else(odd)?,
            file: text(&v["path"]),
        })),
        Some("error") => Err(text(&v["error"]).unwrap_or_else(odd)),
        Some(_) => Ok(None),
        None => Err(odd()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(installed("0.3.40 (abc1234)"), Some("0.3.40"));
        assert_eq!(installed("dev"), None);
        assert!(newer("0.3.100", "0.3.99") && !newer("0.3.9", "0.3.9") && !newer("0.2.9", "0.3.1"));
        assert!(!newer("", "0.3.1") && !newer("1.2.3.4", "0.3.1"));
    }

    #[test]
    fn the_command_is_read() {
        let found = answer(
            r#"{"status": "available", "version": "0.3.41", "asset": {"size": 9, "sha256": "ab", "name": "x"}}"#,
        );
        let u = found.unwrap().unwrap();
        assert_eq!((u.version.as_str(), u.size, u.file), ("0.3.41", 9, None));
        assert_eq!(answer(r#"{"status": "up_to_date"}"#), Ok(None));
        assert_eq!(
            answer(r#"{"status": "error", "error": "no net"}"#),
            Err("no net".into())
        );
        assert!(answer("").is_err() && answer(r#"{"status": "available", "version": "x"}"#).is_err());
    }
}
