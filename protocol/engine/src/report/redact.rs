//! Log redaction shared with the Android app's `utils/RedactedLog.redact`: names and addresses of
//! the user's PCs, URLs, e-mail, IP and MAC addresses, UUIDs, keys, Android paths, the user's
//! name in Windows, macOS and Linux home folders, and PINs are replaced by marks such as `[PC]`,
//! `[user]` or `[address]`.
//!
//! The cases in `tests/fixtures/redact` are replayed against both (cargo `redact_contract` and
//! JUnit `RedactedLogContractTest`), so the two stay equal. The patterns use Java's ASCII
//! classes (`\w`, `\d`, `\s`, `\b`), not Unicode ones, except that e-mail addresses may hold any
//! character past ASCII. Message lengths count characters where Java counts UTF-16 units, which
//! differs only outside the Basic Multilingual Plane.

use std::sync::{LazyLock, RwLock};

use regex::Regex;

/// Longest message [`Secrets::redact`] keeps, in characters; longer ones are cut and get `…`.
pub const MAX_MESSAGE_CHARS: usize = 300;

/// Fixed event lines that pass unchanged (`RedactedLog.EVENTS`).
pub const EVENTS: &[&str] = &[
    "Stream starting",
    "Stream connected",
    "Stream stopping",
    "Stream failed",
    "Stream disconnected",
    "Stream activity destroyed",
    "Stream restored after process death",
    "Pairing started",
    "Pairing succeeded",
    "Pairing failed",
    "Pairing cancelled",
    "USB controller attached",
    "USB controller detached",
    "USB permission denied",
    "Bluetooth or Android controller detached",
    "Connection test started",
    "Connection test finished",
];

// Java's `\S`; `(?-u:\b)` is its ASCII word boundary.
const NOT_SPACE: &str = r"[^ \t\n\x0B\x0C\r]";
// The letters of an e-mail address: `\w` and any other character past ASCII, as in `RedactedLog`
// (Android's `\w` is Unicode, the JVM's is ASCII).
const MAIL_WORD: &str = r"A-Za-z0-9_\x{80}-\x{10FFFF}";

/// IPv6 and MAC addresses: groups around a `::`, or five to eight groups without one. Shorter
/// runs such as the chroma format `4:4:4` or a time `00:01:23` are no address and stay readable.
const IPV6_OR_MAC: &str = r"(?:[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){0,6}::[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){0,6}|(?:[0-9a-fA-F]{1,4}:){4,7}[0-9a-fA-F]{1,4})(?:%[A-Za-z0-9_]+)?";

/// In order: keys and certificates in PEM, whole or cut off, URLs, e-mail addresses, IPv4, IPv6
/// and MAC addresses (colons, then dashes), UUIDs,
/// long hex, keys and other long tokens, Android paths. Each with the mark that replaces it.
static SENSITIVE: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"(?s)-----BEGIN [A-Z0-9 ]+-----.*?(?:-----END [A-Z0-9 ]+-----|\z)".into(),
            "[data]",
        ),
        (format!("[a-zA-Z][a-zA-Z0-9+.-]*://{NOT_SPACE}+"), "[url]"),
        (
            format!(r"[{MAIL_WORD}.+-]+@[{MAIL_WORD}-]+(?:\.[{MAIL_WORD}-]+)+"),
            "[email]",
        ),
        (r"(?-u:\b)[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?::[0-9]+)?(?-u:\b)".into(), "[address]"),
        (IPV6_OR_MAC.into(), "[address]"),
        // MAC addresses written with dashes, as Windows does. Dates and UUIDs have longer groups.
        (r"(?-u:\b)[0-9a-fA-F]{2}(?:-[0-9a-fA-F]{2}){5}(?-u:\b)".into(), "[address]"),
        (
            r"(?-u:\b)[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}(?-u:\b)".into(),
            "[id]",
        ),
        (r"(?-u:\b)[0-9a-fA-F]{16,}(?-u:\b)".into(), "[hex]"),
        (r"[A-Za-z0-9+/=_-]{32,}".into(), "[data]"),
        (format!("(?:/storage|/sdcard|/data/user|/data/data|content:){NOT_SPACE}*"), "[path]"),
    ]
    .into_iter()
    .map(|(pattern, mark)| (Regex::new(&pattern).expect("redaction pattern"), mark))
    .collect()
});

/// A folder or file name in a path: no separator, space or character Windows forbids in names. An
/// apostrophe belongs to it before a letter (`O'Brien`), else it ends a quoted path.
const PATH_NAME: &str = r#"[^\\/ \t\n\x0B\x0C\r"'<>|:*?]+(?:'[A-Za-z\x{80}-\x{10FFFF}][^\\/ \t\n\x0B\x0C\r"'<>|:*?]*)*"#;

/// A user's home folder in a path, up to the user's name, which becomes `[user]`: `C:\Users\`
/// (any case, either separator, doubled in escaped text) and `Documents and Settings` on
/// Windows, `/Users/` on macOS and `/home/` on Linux. A name with spaces counts as one only up
/// to the separator after it; at the end of the path its first word goes.
static USER_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&user_path()).expect("user path pattern"));

/// [`USER_PATH`] over bytes, for [`can_cut`].
static USER_PATH_BYTES: LazyLock<regex::bytes::Regex> =
    LazyLock::new(|| regex::bytes::Regex::new(&user_path()).expect("user path pattern"));

/// How far around a cut [`can_cut`] looks for a user folder's path: its prefix and a long name.
const USER_PATH_WINDOW: usize = 320;

fn user_path() -> String {
    format!(
        r"((?-u:\b)[A-Za-z]:[\\/]+(?i-u:users|documents and settings)[\\/]+|/(?:Users|home)/+)(?:{PATH_NAME}(?: +{PATH_NAME})*([\\/])|{PATH_NAME})"
    )
}

/// A secret's keyword and up to three separators, then the secret itself.
static PIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u:\b)((?i-u:pin|otp|pass|password|passphrase|passcode|secret|token|key))(?-u:\b)([^A-Za-z0-9_]{{0,3}}){NOT_SPACE}+"
    ))
    .expect("PIN pattern")
});

/// Text that ends in a secret's keyword and its separators, its value still to come: what
/// [`can_cut`] keeps together. Over bytes, so separators may be up to 3 characters of 4 bytes.
static KEYWORD_END: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(
        r"(?-u:\b)(?i-u:pin|otp|pass|password|passphrase|passcode|secret|token|key)(?-u:\b)(?-u:[^A-Za-z0-9_]){0,12}\z",
    )
    .expect("keyword pattern")
});

/// How far back from a cut [`can_cut`] looks for a keyword: the longest keyword and separators.
const KEYWORD_END_WINDOW: usize = 24;

/// Pairing messages may carry the PIN as a bare number.
static SHORT_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)[0-9]{4,8}(?-u:\b)").expect("number pattern"));

/// Whether two characters are one letter in any case, as Java's `CASE_INSENSITIVE | UNICODE_CASE`
/// compares them. (`regex` is built without its Unicode case tables, so it cannot do this.)
fn same_letter(a: char, b: char) -> bool {
    a == b
        || a.eq_ignore_ascii_case(&b)
        || (!a.is_ascii() || !b.is_ascii())
            && (a.to_lowercase().eq(b.to_lowercase()) || a.to_uppercase().eq(b.to_uppercase()))
}

/// How many bytes at the start of `text` are `secret` in any case. That may be more or fewer than
/// `secret` has: letters differ in length between cases.
fn starts_with_secret(text: &str, secret: &str) -> Option<usize> {
    let mut rest = text.chars();
    for letter in secret.chars() {
        if !same_letter(rest.next()?, letter) {
            return None;
        }
    }
    Some(text.len() - rest.as_str().len())
}

/// Names and addresses known to belong to the user's PCs, replaced by `[PC]` wherever they
/// appear (`RedactedLog.SECRETS`), in any case: Windows and mDNS names have none, and resolvers
/// print them in lower case.
#[derive(Debug, Default, Clone)]
pub struct Secrets {
    /// Longest first, matching the order in Android's compiled pattern.
    list: Vec<String>,
}

impl Secrets {
    pub const fn new() -> Self {
        Self { list: Vec::new() }
    }

    /// Adds a PC name or address; blanks and single characters are ignored, as in Java.
    pub fn add(&mut self, secret: &str) {
        let secret = secret.trim();
        if secret.chars().count() < 2 || self.list.iter().any(|s| s == secret) {
            return;
        }
        self.list.push(secret.to_owned());
        self.list.sort_by(|a, b| {
            b.chars()
                .count()
                .cmp(&a.chars().count())
                .then_with(|| a.cmp(b))
        });
    }

    /// `RedactedLog.redact`: one message on one line, at most [`MAX_MESSAGE_CHARS`] long.
    pub fn redact(&self, message: &str) -> String {
        if EVENTS.contains(&message) {
            return message.to_owned();
        }
        let text = self.scrub(&message.replace(['\n', '\r'], " "));
        match text.char_indices().nth(MAX_MESSAGE_CHARS) {
            Some((cut, _)) => format!("{}…", &text[..cut]),
            None => text,
        }
    }

    /// Match the original text so a saved `::1` cannot split `fe80::1` and leave its prefix
    /// visible. Merge overlapping matches before writing any marks, including for a PC named PC.
    fn mark_pcs(&self, text: &str) -> String {
        let mut spans = Vec::new();
        for secret in &self.list {
            // At every letter: the next occurrence can overlap this one.
            for (start, _) in text.char_indices() {
                if let Some(len) = starts_with_secret(&text[start..], secret) {
                    spans.push((start, start + len, true));
                }
            }
        }
        if spans.is_empty() {
            return text.to_owned();
        }
        for (pattern, mark) in SENSITIVE.iter() {
            if *mark == "[address]" {
                spans.extend(pattern.find_iter(text).map(|m| (m.start(), m.end(), false)));
            }
        }
        spans.sort_unstable_by_key(|&(start, _, _)| start);
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut spans = spans.into_iter().peekable();
        while let Some(&(start, mut end, _)) = spans.peek() {
            let mut known = false;
            let mut address = false;
            let mut known_end = 0;
            while let Some((left, right, pc)) = spans.next_if(|&(left, _, _)| left < end) {
                end = end.max(right);
                known |= pc;
                address |= !pc;
                if pc && left == start {
                    known_end = known_end.max(right);
                }
            }
            // Unrelated addresses still follow the normal URL, e-mail and address rules below.
            if known {
                out.push_str(&text[copied..start]);
                let mark = if address && known_end < end {
                    "[address]"
                } else {
                    "[PC]"
                };
                out.push_str(mark);
                copied = end;
            }
        }
        out.push_str(&text[copied..]);
        out
    }

    /// The replacements of [`Secrets::redact`] alone, for a line of a log file: line breaks and
    /// the length stay as they are.
    pub fn scrub(&self, text: &str) -> String {
        let mut text = self.mark_pcs(text);
        if let std::borrow::Cow::Owned(replaced) = USER_PATH.replace_all(&text, "${1}[user]${2}") {
            text = replaced;
        }
        for (pattern, mark) in SENSITIVE.iter() {
            if let std::borrow::Cow::Owned(replaced) = pattern.replace_all(&text, *mark) {
                text = replaced;
            }
        }
        if let std::borrow::Cow::Owned(replaced) = PIN.replace_all(&text, "${1}${2}[omitted]") {
            text = replaced;
        }
        if text.to_lowercase().contains("pair")
            && let std::borrow::Cow::Owned(replaced) = SHORT_NUMBER.replace_all(&text, "[omitted]")
        {
            text = replaced;
        }
        text
    }

    /// Whether a line too long to hold can be cut before its byte `at` with each part scrubbed
    /// alone and nothing let through: no PC name or user folder's path runs across the cut, and
    /// the text before it does not end in a keyword whose secret would start the next part, where
    /// nothing names it.
    pub fn can_cut(&self, text: &[u8], at: usize) -> bool {
        if at == 0 || at >= text.len() {
            return true;
        }
        if KEYWORD_END.is_match(&text[at.saturating_sub(KEYWORD_END_WINDOW)..at]) {
            return false;
        }
        let start = at.saturating_sub(USER_PATH_WINDOW);
        let around = &text[start..(at + USER_PATH_WINDOW).min(text.len())];
        if USER_PATH_BYTES
            .find_iter(around)
            .any(|path| start + path.start() < at && at < start + path.end())
        {
            return false;
        }
        self.list.iter().all(|secret| {
            // The most bytes the name can have here: four for each of its letters.
            let reach = 4 * secret.chars().count();
            let mut offset = (at + 1).saturating_sub(reach);
            let window = &text[offset..(at + reach - 1).min(text.len())];
            // The window's ends may cut a letter in two; a name across `at` lies between them.
            !window.utf8_chunks().any(|chunk| {
                let (valid, start) = (chunk.valid(), offset);
                offset += valid.len() + chunk.invalid().len();
                valid
                    .char_indices()
                    .take_while(|(i, _)| start + i < at)
                    .any(|(i, _)| {
                        starts_with_secret(&valid[i..], secret)
                            .is_some_and(|len| start + i + len > at)
                    })
            })
        })
    }
}

static SECRETS: RwLock<Secrets> = RwLock::new(Secrets::new());

/// Adds a PC name or address to the process-wide secrets that [`redact`] and [`scrub`] use.
pub fn add_secret(secret: &str) {
    SECRETS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .add(secret);
}

/// [`Secrets::redact`] with the process-wide secrets.
pub fn redact(message: &str) -> String {
    SECRETS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .redact(message)
}

/// [`Secrets::scrub`] with the process-wide secrets.
pub fn scrub(text: &str) -> String {
    SECRETS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .scrub(text)
}

/// [`Secrets::can_cut`] with the process-wide secrets.
pub fn can_cut(text: &[u8], at: usize) -> bool {
    SECRETS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .can_cut(text, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_links_secrets_never_stay_even_without_its_scheme() {
        let text = redact("pair?v=1&host=pc otp=9876 pass=swordfish OTP: abcde");
        for secret in ["9876", "swordfish", "abcde"] {
            assert!(!text.contains(secret), "{text}");
        }
    }

    #[test]
    fn the_longest_secret_goes_first_and_short_ones_are_ignored() {
        let mut secrets = Secrets::new();
        secrets.add("desk");
        secrets.add(" desktop.lan ");
        secrets.add("x");
        secrets.add("desk");
        assert_eq!(secrets.list, ["desktop.lan", "desk"]);
        assert_eq!(secrets.redact("desktop.lan and desk"), "[PC] and [PC]");
    }

    #[test]
    fn scrub_keeps_line_breaks_and_length() {
        let secrets = Secrets::new();
        let long = format!("{}\r\n", "word ".repeat(100));
        assert_eq!(secrets.scrub(&long), long);
        assert_eq!(secrets.redact(&long).chars().count(), MAX_MESSAGE_CHARS + 1);
    }

    #[test]
    fn a_pc_named_pc_does_not_mark_the_marks() {
        let mut secrets = Secrets::new();
        secrets.add("Gaming PC");
        secrets.add("PC");
        assert_eq!(secrets.scrub("Gaming PC wakes PC"), "[PC] wakes [PC]");
        assert_eq!(secrets.scrub("[PC] in the text"), "[[PC]] in the text");
    }

    #[test]
    fn a_cut_keeps_a_keyword_with_its_secret_and_a_pc_name_whole() {
        let mut secrets = Secrets::new();
        secrets.add("Gaming PC");
        let text = b"pairing done, PIN : 4711 with Gaming PC now";
        let at = |word: &str| {
            let word = word.as_bytes();
            text.windows(word.len()).position(|w| w == word).unwrap()
        };
        // Between the keyword and its value, and inside the PC's name, are no places to cut.
        assert!(!secrets.can_cut(text, at(": 4711")));
        assert!(!secrets.can_cut(text, at("4711")));
        assert!(!secrets.can_cut(text, at("PC now")));
        assert!(!secrets.can_cut(text, at("ming")));
        // Before the keyword, after the value and around the name are.
        for word in ["PIN", "with", "Gaming", "now", "done"] {
            assert!(secrets.can_cut(text, at(word)), "{word}");
        }
        assert!(secrets.can_cut(b"Token", 5));
        assert!(!secrets.can_cut(b"a key=", 6 - 1));
        assert!(
            secrets.can_cut(b"monkey value", 7),
            "a keyword inside a word is none"
        );
    }

    #[test]
    fn a_pc_name_goes_in_any_case() {
        let mut secrets = Secrets::new();
        secrets.add("DESKTOP-AB12");
        secrets.add("Büro-PC");
        // The Kelvin sign is a k of three bytes.
        secrets.add("kino");
        assert_eq!(
            secrets.scrub("desktop-ab12.local, BÜRO-PC and \u{212A}INO\n"),
            "[PC].local, [PC] and [PC]\n"
        );
        assert_eq!(secrets.scrub("desktop-ab1 Buro-PC"), "desktop-ab1 Buro-PC");
    }

    #[test]
    fn a_cut_keeps_a_pc_name_in_another_case_whole() {
        let mut secrets = Secrets::new();
        secrets.add("büro-kino");
        let text = "é BÜRO-\u{212A}INO é".as_bytes();
        let (start, end) = ("é ".len(), text.len() - " é".len());
        for at in 1..text.len() {
            assert_eq!(secrets.can_cut(text, at), at <= start || at >= end, "{at}");
        }
    }

    #[test]
    fn a_cut_keeps_a_user_folders_path_whole() {
        let secrets = Secrets::new();
        let text = br"saved C:\Users\John Smith\AppData\x.json and /home/alice done";
        let at = |word: &str| {
            let word = word.as_bytes();
            text.windows(word.len()).position(|w| w == word).unwrap()
        };
        // Inside the prefix and the name, of either kind of path, are no places to cut.
        for word in [r"sers\", "John", "Smith", "ith", "ome/", "alice", "ice"] {
            assert!(!secrets.can_cut(text, at(word)), "{word}");
        }
        // Before the path and after the name are.
        for word in [r"C:\", r"AppData", "and", "done"] {
            assert!(secrets.can_cut(text, at(word)), "{word}");
        }
    }

    #[test]
    fn the_process_wide_secrets_are_used() {
        add_secret("Process-wide PC");
        assert_eq!(redact("Process-wide PC is offline"), "[PC] is offline");
        assert_eq!(scrub("Process-wide PC\n"), "[PC]\n");
    }
}
