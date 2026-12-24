//! Tasks saved under a name, on this computer only: one `name<TAB>request` per
//! line in `%APPDATA%\Freefall\tasks.txt`. Running one asks its request again;
//! the brain reads the same file for "run <name>" (server/saved.py). Pure.

/// As many as the brain's routines.
pub const MAX: usize = 32;
const MAX_NAME: usize = 40;

pub type Tasks = Vec<(String, String)>;

pub fn parse(text: &str) -> Tasks {
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(n, r)| (n.to_string(), r.to_string()))
        .collect()
}

pub fn format(tasks: &Tasks) -> String {
    tasks.iter().map(|(n, r)| format!("{n}\t{r}\n")).collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Letters and digits only, as the brain compares names (accents apart).
fn key(s: &str) -> String {
    one_line(&s.to_lowercase().replace(|c: char| !c.is_alphanumeric(), " "))
}

/// Whether this request, or its name, is saved already.
pub fn has(tasks: &Tasks, request: &str) -> bool {
    tasks.iter().any(|(_, r)| *r == one_line(request))
}

/// Why this request cannot be saved under any name.
pub fn blocked(tasks: &Tasks, request: &str) -> Option<&'static str> {
    if tasks.len() >= MAX {
        return Some("32 tasks are saved already. Delete one first, with the Tasks button.");
    }
    holds_secret(request).then_some("Not saved: this task seems to hold a password, a card number or a key.")
}

/// Add a task, or say why not.
pub fn add(tasks: &mut Tasks, name: &str, request: &str) -> Result<String, &'static str> {
    let (name, request) = (one_line(name), one_line(request));
    if key(&name).is_empty() {
        return Err("Type a name with letters, for example: my music");
    }
    if name.chars().count() > MAX_NAME {
        return Err("This name is too long: 40 characters at most.");
    }
    if tasks.iter().any(|(n, _)| key(n) == key(&name)) {
        return Err("This name is already used. Type another one.");
    }
    if let Some(why) = blocked(tasks, &request) {
        return Err(why);
    }
    tasks.push((name.clone(), request));
    Ok(name)
}

/// Words that come with a secret, and the shapes of card numbers and keys.
/// shortcut: a bare password with none of these words is not seen; the brain
/// asks before it types in a password field anyway.
pub fn holds_secret(text: &str) -> bool {
    const WORDS: [&str; 24] = [
        "password",
        "passwords",
        "passwd",
        "passcode",
        "passphrase",
        "pwd",
        "mdp",
        "secret",
        "secrets",
        "token",
        "cvv",
        "cvc",
        "otp",
        "iban",
        "contraseña",
        "mot de passe",
        "mots de passe",
        "code pin",
        "pin code",
        "code de carte",
        "api key",
        "clé api",
        "cle api",
        "كلمة السر",
    ];
    let words = format!(" {} ", key(text));
    if WORDS.iter().any(|w| words.contains(&format!(" {w} "))) || words.contains("كلمة المرور") {
        return true;
    }
    // 13 digits or more in a row, spaces and dashes aside: a card or account.
    let mut digits = 0;
    for c in text.chars() {
        match c {
            '0'..='9' => digits += 1,
            ' ' | '-' => {}
            _ => digits = 0,
        }
        if digits >= 13 {
            return true;
        }
    }
    text.split_whitespace().any(|w| {
        let link = w.contains("://");
        (link && w.contains('@'))
            || (!link
                && w.len() >= 20
                && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+/=.".contains(&b))
                && w.bytes().any(|b| b.is_ascii_digit())
                && w.bytes().any(|b| b.is_ascii_alphabetic()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_are_added_once_each_and_read_back() {
        let mut t = Tasks::new();
        assert_eq!(
            add(&mut t, "  Ma\tmusique ", "open youtube\nand play dido"),
            Ok("Ma musique".into())
        );
        assert!(add(&mut t, "ma musique !", "x").unwrap_err().contains("already used"));
        assert!(add(&mut t, " .. ", "x").is_err() && add(&mut t, &"n".repeat(41), "x").is_err());
        assert_eq!(parse(&format(&t)), t);
        assert!(has(&t, "open youtube and play dido") && !has(&t, "open youtube"));
        for i in 1..MAX {
            add(&mut t, &format!("n{i}"), "x").unwrap();
        }
        assert!(add(&mut t, "one more", "x").unwrap_err().contains("Delete one"));
        assert_eq!(parse("no tab\n"), Tasks::new());
    }

    #[test]
    fn a_request_with_a_secret_is_not_saved() {
        for s in [
            "log in with password hunter2",
            "tape mon mot de passe : abc",
            "Mot de passe=abc",
            "pay with 4111 1111 1111 1111",
            "use sk-proj-abcdefgh12345678ijkl",
            "open https://me:pw@site.com",
        ] {
            assert!(holds_secret(s), "{s}");
        }
        for s in [
            "open youtube and play a Celine Dion song",
            "ouvre https://www.youtube.com/watch?v=dQw4w9WgXcQ12345",
            "press the enter key 3 times",
            "write 10 in A1 and 20 in A2",
        ] {
            assert!(!holds_secret(s), "{s}");
        }
    }
}
