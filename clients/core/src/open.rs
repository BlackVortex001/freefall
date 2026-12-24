//! `open "<target>"` off macOS: what a Windows or Linux client may open.
//! An app by its Start menu name, or a plain http(s) link to a named host.
//! Anything else (a path, a file, another scheme, a program with arguments)
//! is refused here, before any OS call.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    /// A Start menu app's name as the model wrote it ("Microsoft Edge").
    App(String),
    /// A checked link, lowercased scheme and host; `host` is shown to the
    /// person before it opens.
    Link { url: String, host: String },
}

impl OpenTarget {
    /// `observed.open` in the acknowledgement.
    pub fn kind(&self) -> &'static str {
        match self {
            OpenTarget::App(_) => "app",
            OpenTarget::Link { .. } => "url",
        }
    }
}

const REFUSED: &str = "bad_command: open takes a Start menu app's name or an http(s) link";

pub fn parse(text: &str) -> Result<OpenTarget, String> {
    let text = text.trim();
    if let Some((scheme, _)) = text.split_once(':')
        && !scheme.is_empty()
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return link(text).ok_or_else(|| REFUSED.into());
    }
    let bad = |c: char| c.is_control() || "\\/:*?\"<>|".contains(c);
    if text.is_empty() || text.chars().any(bad) || text.chars().all(|c| c == '.') {
        return Err(REFUSED.into());
    }
    Ok(OpenTarget::App(text.to_string()))
}

/// http or https, a named host (no IP address, no localhost, no user info),
/// printable ASCII only and well-formed escapes.
fn link(text: &str) -> Option<OpenTarget> {
    let (scheme, rest) = text.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !rest.chars().all(|c| c.is_ascii_graphic() && !"\\\"<>`{}|^".contains(c)) {
        return None;
    }
    let bytes = rest.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'%' {
            // A well-formed escape, and never an escaped control character.
            let pair = rest.get(i + 1..i + 3)?;
            let v = u8::from_str_radix(pair, 16).ok()?;
            if v < 0x20 || v == 0x7f {
                return None;
            }
        }
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port
        && (p.is_empty() || p.len() > 5 || !p.chars().all(|c| c.is_ascii_digit()) || p.parse::<u32>().ok()? > 65535)
    {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let tld = labels.last()?;
    if labels.len() < 2
        || !labels.iter().all(label_ok)
        || tld.len() < 2
        || !tld.chars().all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let port = port.map(|p| format!(":{p}")).unwrap_or_default();
    Some(OpenTarget::Link {
        url: format!("{scheme}://{host}{port}{tail}"),
        host,
    })
}

/// The Start menu entry `want` names: an exact name (any case), else the
/// only name that contains it. Several entries for different apps, or none:
/// refused, with the names to choose from. `entries` are (name, id); entries
/// with the same id are one app.
pub fn pick<'a, T: PartialEq>(entries: &'a [(String, T)], want: &str) -> Result<&'a (String, T), String> {
    let want = want.trim().to_lowercase();
    let want = want.strip_suffix(".exe").unwrap_or(&want).trim();
    if want.is_empty() {
        return Err("bad_command: open needs an app's name".into());
    }
    let exact: Vec<_> = entries.iter().filter(|(n, _)| n.to_lowercase() == want).collect();
    let found = if exact.is_empty() {
        entries
            .iter()
            .filter(|(n, _)| n.to_lowercase().contains(want))
            .collect()
    } else {
        exact
    };
    match found.as_slice() {
        [] => Err(format!("bad_command: no Start menu app is named \"{want}\"")),
        [first, rest @ ..] if rest.iter().all(|e| e.1 == first.1) => Ok(first),
        // One name listed twice (all users and this user, say): the first,
        // which callers list machine-wide first.
        [first, rest @ ..] if rest.iter().all(|e| e.0.to_lowercase() == first.0.to_lowercase()) => Ok(first),
        many => {
            let mut names: Vec<&str> = many.iter().map(|(n, _)| n.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            names.truncate(8);
            Err(format!(
                "bad_command: several Start menu apps match \"{want}\": {}; open one by its full name",
                names.join(", ")
            ))
        }
    }
}

/// The program file an app is usually registered under when the Start menu
/// has no entry for it: "Google Chrome" is `chrome.exe`.
pub fn program_file(want: &str) -> Option<String> {
    let want = want.trim().to_lowercase();
    let want = want.strip_suffix(".exe").unwrap_or(&want).trim();
    let name = ["google ", "mozilla ", "microsoft "]
        .iter()
        .find_map(|maker| want.strip_prefix(maker))
        .unwrap_or(want);
    let name = if name == "edge" { "msedge" } else { name };
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_+".contains(c));
    plain.then(|| format!("{name}.exe"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Option<String> {
        match parse(s) {
            Ok(OpenTarget::Link { url, .. }) => Some(url),
            _ => None,
        }
    }

    #[test]
    fn only_plain_links_to_a_named_host_open() {
        assert_eq!(
            url("HTTPS://Example.COM/a?b=1#c").as_deref(),
            Some("https://example.com/a?b=1#c")
        );
        assert_eq!(
            url("http://www.bing.com:8080/search?q=weather%20paris").as_deref(),
            Some("http://www.bing.com:8080/search?q=weather%20paris")
        );
        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            "ms-settings:privacy",
            "javascript:alert(1)",
            "https://user@example.com/",
            "https://127.0.0.1/",
            "http://localhost:8765/v1/session",
            "https://example.com\\..\\x",
            "https://exаmple.com/", // Cyrillic a
            "https://example.com/a b",
            "https://example.com/%zz",
            "https://example.com/a%0aSet-Cookie",
            "https://example.com/%7",
            "https://example.com:99999/",
            "https://-bad.com/",
            "https:///path",
            "C:\\Windows\\notepad.exe",
            "\\\\server\\share\\x.exe",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn app_names_are_names_never_paths() {
        assert_eq!(parse(" Microsoft Edge "), Ok(OpenTarget::App("Microsoft Edge".into())));
        assert_eq!(parse("Paint.NET"), Ok(OpenTarget::App("Paint.NET".into())));
        for bad in ["", "..", "notepad.exe /c", "a\\b", "cmd|calc", "x\ny"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_app_missing_from_the_start_menu_has_a_program_file() {
        for name in ["Google Chrome", "chrome", " CHROME.exe "] {
            assert_eq!(program_file(name).as_deref(), Some("chrome.exe"), "{name}");
        }
        assert_eq!(program_file("Microsoft Edge").as_deref(), Some("msedge.exe"));
        for bad in ["", " ", "visual studio", "..", "a.b", "é"] {
            assert_eq!(program_file(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn an_exact_name_wins_then_a_single_containing_name() {
        let apps: Vec<(String, u8)> = vec![
            ("Microsoft Edge".into(), 1),
            ("Word".into(), 2),
            ("WordPad".into(), 3),
            ("Notepad".into(), 4),
            ("Notepad".into(), 4),
            ("Firefox".into(), 5),
            ("firefox".into(), 6),
        ];
        assert_eq!(pick(&apps, "edge").unwrap().1, 1);
        assert_eq!(pick(&apps, "word").unwrap().1, 2, "exact beats contains");
        assert_eq!(pick(&apps, "NOTEPAD.exe").unwrap().1, 4, "one app listed twice");
        assert_eq!(pick(&apps, "Firefox").unwrap().1, 5, "two entries, one name: the first");
        let many = pick(&apps, "pad").unwrap_err();
        assert!(many.contains("Notepad, WordPad"), "{many}");
        assert!(pick(&apps, "excel").unwrap_err().contains("no Start menu app"));
        assert!(pick(&apps, ".exe").is_err(), "an empty name matches nothing");
    }
}
