//! The launcher's words. English is the source: the literal at the call site is the key, and
//! [`tr`] returns it unchanged for English. Every other language has a JSONL table keyed by the
//! English literal (`strings/<code>.jsonl`, one `["english", "translated"]` entry per line),
//! worded like the Android app's translations of the same text.
//!
//! - `tr("Add PC")` is the text of a button, label or message.
//! - `trf("Remove {}?", &[&name])` fills `{}` (or `{0}`, `{1}` when a language needs another order).
//! - `en("Offline")` marks a literal in a table or constant whose text is translated where it is
//!   used, with `tr(value)`.
//!
//! A test reads the UI sources, collects the literals inside these three calls and requires an
//! entry for each in every table; another one finds UI calls that still take a bare literal.
//! Tables are embedded as raw UTF-8 data (`include_str!`) and parsed once on demand per language;
//! lookups do not allocate except `trf`, which is for text that is formatted anyway.

use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::config::Language;

/// A language Nightjar has. The order is [`LANGS`]'s.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    En = 0,
    De,
    Es,
    Fr,
    It,
    Ja,
    Ko,
    Pl,
    PtBr,
    Ru,
    Tr,
    Uk,
    Vi,
    ZhHans,
    ZhHant,
}

/// Each language: the system language code it answers to, its own name, and its embedded JSONL
/// table (`["english", "translated"]` per line).
const LANGS: [(Lang, &str, &str, &str); 15] = [
    (Lang::En, "en", "English", ""),
    (Lang::De, "de", "Deutsch", include_str!("strings/de.jsonl")),
    (Lang::Es, "es", "Español", include_str!("strings/es.jsonl")),
    (Lang::Fr, "fr", "Français", include_str!("strings/fr.jsonl")),
    (Lang::It, "it", "Italiano", include_str!("strings/it.jsonl")),
    (Lang::Ja, "ja", "日本語", include_str!("strings/ja.jsonl")),
    (Lang::Ko, "ko", "한국어", include_str!("strings/ko.jsonl")),
    (Lang::Pl, "pl", "Polski", include_str!("strings/pl.jsonl")),
    (
        Lang::PtBr,
        "pt",
        "Português (Brasil)",
        include_str!("strings/pt_br.jsonl"),
    ),
    (Lang::Ru, "ru", "Русский", include_str!("strings/ru.jsonl")),
    (Lang::Tr, "tr", "Türkçe", include_str!("strings/tr.jsonl")),
    (
        Lang::Uk,
        "uk",
        "Українська",
        include_str!("strings/uk.jsonl"),
    ),
    (
        Lang::Vi,
        "vi",
        "Tiếng Việt",
        include_str!("strings/vi.jsonl"),
    ),
    (
        Lang::ZhHans,
        "zh-hans",
        "简体中文",
        include_str!("strings/zh_hans.jsonl"),
    ),
    (
        Lang::ZhHant,
        "zh-hant",
        "繁體中文",
        include_str!("strings/zh_hant.jsonl"),
    ),
];

fn parse_table(raw: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for (line_no, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let pair: (String, String) = serde_json::from_str(trimmed)
            .unwrap_or_else(|err| panic!("invalid string table row {}: {err}", line_no + 1));
        entries.push(pair);
    }
    entries
}

fn entries_slice(lang: Lang) -> &'static [(String, String)] {
    static ENTRIES: [OnceLock<Vec<(String, String)>>; LANGS.len()] =
        [const { OnceLock::new() }; LANGS.len()];
    ENTRIES[lang.index()]
        .get_or_init(|| parse_table(LANGS[lang.index()].3))
        .as_slice()
}

impl Lang {
    fn index(self) -> usize {
        self as usize
    }

    /// Its name in itself ("Deutsch").
    pub fn name(self) -> &'static str {
        LANGS[self.index()].2
    }

    /// Its English name, for a list whose fonts cannot draw [`Lang::name`] (Japanese in a
    /// Russian menu: each language loads only its own system font).
    pub fn english_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::De => "German",
            Lang::Es => "Spanish",
            Lang::Fr => "French",
            Lang::It => "Italian",
            Lang::Ja => "Japanese",
            Lang::Ko => "Korean",
            Lang::Pl => "Polish",
            Lang::PtBr => "Portuguese (Brazil)",
            Lang::Ru => "Russian",
            Lang::Tr => "Turkish",
            Lang::Uk => "Ukrainian",
            Lang::Vi => "Vietnamese",
            Lang::ZhHans => "Chinese (Simplified)",
            Lang::ZhHant => "Chinese (Traditional)",
        }
    }

    /// Whether numbers take a decimal comma ("1,5 ms"). English, Japanese, Korean and Chinese
    /// write a point.
    pub fn decimal_comma(self) -> bool {
        !matches!(
            self,
            Lang::En | Lang::Ja | Lang::Ko | Lang::ZhHans | Lang::ZhHant
        )
    }

    /// Every language, in the settings' order.
    pub fn all() -> impl Iterator<Item = Lang> {
        LANGS.iter().map(|l| l.0)
    }

    /// The text of its table: what the fonts have to draw.
    pub fn texts(self) -> impl Iterator<Item = &'static str> {
        self.entries().map(|e| e.1)
    }

    /// Its entries: `(english, translated)`.
    fn entries(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        entries_slice(self)
            .iter()
            .map(|(en, tr)| (en.as_str(), tr.as_str()))
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

#[cfg(any(test, feature = "test-lang"))]
thread_local! {
    /// A test's own language, so tests that look at German do not change English ones.
    static TEST_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

/// The language in use.
pub fn current() -> Lang {
    #[cfg(any(test, feature = "test-lang"))]
    if let Some(lang) = TEST_LANG.with(std::cell::Cell::get) {
        return lang;
    }
    LANGS
        .get(usize::from(CURRENT.load(Ordering::Relaxed)))
        .map_or(Lang::En, |l| l.0)
}

pub fn set(lang: Lang) {
    // Tests run in parallel: each sets its own language.
    #[cfg(any(test, feature = "test-lang"))]
    TEST_LANG.with(|l| l.set(Some(lang)));
    #[cfg(not(any(test, feature = "test-lang")))]
    CURRENT.store(u8::try_from(lang.index()).unwrap_or(0), Ordering::Relaxed);
}

/// The language a system locale code names: "de", "de-at", "pt-br", "zh-tw". Chinese is
/// Traditional for Taiwan, Hong Kong and Macao (or a "hant" script), else Simplified.
pub fn from_code(code: &str) -> Option<Lang> {
    let code = code.to_ascii_lowercase().replace('_', "-");
    let mut parts = code.split('-');
    let language = parts.next()?;
    if language == "zh" {
        // A script ("zh-Hans-HK") says it; else the region does.
        let rest: Vec<&str> = parts.collect();
        let traditional = rest.contains(&"hant")
            || (!rest.contains(&"hans") && rest.iter().any(|p| matches!(*p, "tw" | "hk" | "mo")));
        let code = if traditional { "zh-hant" } else { "zh-hans" };
        return LANGS.iter().find(|l| l.1 == code).map(|l| l.0);
    }
    LANGS.iter().find(|l| l.1 == language).map(|l| l.0)
}

/// What the Language setting means on this system: Auto picks the first of the system's
/// preferred languages that Nightjar has.
pub fn resolve(setting: Language, system: &[String]) -> Lang {
    chosen(setting).unwrap_or_else(|| {
        system
            .iter()
            .find_map(|code| from_code(code))
            .unwrap_or(Lang::En)
    })
}

/// The language a setting names, or None for System default.
pub fn chosen(setting: Language) -> Option<Lang> {
    match setting {
        Language::System => None,
        Language::English => Some(Lang::En),
        Language::German => Some(Lang::De),
        Language::Spanish => Some(Lang::Es),
        Language::French => Some(Lang::Fr),
        Language::Italian => Some(Lang::It),
        Language::Japanese => Some(Lang::Ja),
        Language::Korean => Some(Lang::Ko),
        Language::Polish => Some(Lang::Pl),
        Language::PortugueseBrazil => Some(Lang::PtBr),
        Language::Russian => Some(Lang::Ru),
        Language::Turkish => Some(Lang::Tr),
        Language::Ukrainian => Some(Lang::Uk),
        Language::Vietnamese => Some(Lang::Vi),
        Language::ChineseSimplified => Some(Lang::ZhHans),
        Language::ChineseTraditional => Some(Lang::ZhHant),
    }
}

fn lookup(lang: Lang) -> &'static HashMap<&'static str, &'static str> {
    static TABLES: [OnceLock<HashMap<&'static str, &'static str>>; LANGS.len()] =
        [const { OnceLock::new() }; LANGS.len()];
    TABLES[lang.index()].get_or_init(|| lang.entries().collect())
}

/// `text` in `lang`: its entry when there is one, else `text` itself.
pub fn translate(lang: Lang, text: &str) -> &str {
    match lang {
        Lang::En => text,
        lang => lookup(lang).get(text).copied().unwrap_or(text),
    }
}

/// The first-run line of an identity file that cannot be read; `main.rs` adds the error in
/// parentheses.
pub const PAIRING_KEY_UNREADABLE: &str = en(
    "This device’s pairing key cannot be read. Restore or remove identity.json, then start Nightjar again.",
);

/// How long a notice shows: four seconds, and longer the more there is to read, up to twelve.
/// A Chinese, Japanese or Korean character says about as much as two letters.
pub fn notice_shown(text: &str) -> std::time::Duration {
    let letters: u64 = text
        .chars()
        .map(|c| if c >= '\u{2e80}' { 2 } else { 1 })
        .sum();
    std::time::Duration::from_millis((letters * 70).clamp(4_000, 12_000))
}

/// `text` in the language in use.
pub fn tr(text: &str) -> &str {
    translate(current(), text)
}

/// A bitrate in the player's language: 12.5 Mbps, in German 12,5 Mbit/s.
pub fn megabits(kbps: u32) -> String {
    let number = (f64::from(kbps) / 1000.0).to_string();
    if current().decimal_comma() {
        trf("{} Mbps", &[&number.replace('.', ",")])
    } else {
        trf("{} Mbps", &[&number])
    }
}

/// Marks a literal that is translated where it is used (`tr(value)`).
pub const fn en(text: &'static str) -> &'static str {
    text
}

/// `template` in the language in use, with `args` in place of its `{}` and `{0}`, `{1}`.
pub fn trf(template: &str, args: &[&dyn Display]) -> String {
    fill(tr(template), args)
}

/// Fills `{}` (the next argument) and `{n}` (argument `n`); `{{` and `}}` are braces.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    fill_into(&mut out, template, args);
    out
}

/// Append a translated phrase directly to an existing line.
pub fn fill_into(out: &mut String, template: &str, args: &[&dyn Display]) {
    let mut next = 0;
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut acc: Option<usize> = None;
                let mut invalid = false;
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                    if !invalid
                        && let Some(digit) = d.to_digit(10)
                        && let Some(next_acc) = acc
                            .unwrap_or(0)
                            .checked_mul(10)
                            .and_then(|v| v.checked_add(digit as usize))
                    {
                        acc = Some(next_acc);
                    } else {
                        invalid = true;
                        acc = None;
                    }
                }
                let index = acc.unwrap_or_else(|| {
                    let current = next;
                    next += 1;
                    current
                });
                if let Some(arg) = args.get(index) {
                    let _ = write!(out, "{arg}");
                }
            }
            c => out.push(c),
        }
    }
}

/// The placeholders of a template in the order they appear, each with the argument it shows
/// and whether it names it (`{1}`) rather than taking the next one (`{}`).
#[cfg(test)]
fn placeholders(template: &str) -> Vec<(usize, bool)> {
    let mut found = Vec::new();
    let mut next = 0;
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            rest = &tail[2..];
            continue;
        }
        let Some(end) = tail.find('}') else { break };
        found.push(match tail[1..end].parse::<usize>() {
            Ok(index) => (index, true),
            Err(_) => {
                next += 1;
                (next - 1, false)
            }
        });
        rest = &tail[end + 1..];
    }
    found
}

/// Runs `f` with the language override set for this test thread only.
#[cfg(any(test, feature = "test-lang"))]
pub fn with_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    TEST_LANG.with(|l| l.set(Some(lang)));
    let out = f();
    TEST_LANG.with(|l| l.set(None));
    out
}

#[cfg(test)]
pub(crate) mod tests;
