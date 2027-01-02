use super::*;

/// Runs `f` with the language set for this test only.
pub fn with_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    TEST_LANG.with(|l| l.set(Some(lang)));
    let out = f();
    TEST_LANG.with(|l| l.set(None));
    out
}

#[test]
fn a_longer_notice_shows_longer_within_limits() {
    let seconds = |text: &str| notice_shown(text).as_secs_f32();
    assert_eq!(seconds("Microphone muted"), 4.0);
    assert_eq!(seconds(&"a".repeat(100)), 7.0);
    assert_eq!(seconds(&"字".repeat(50)), 7.0);
    assert_eq!(seconds(&"a".repeat(400)), 12.0);
}

#[test]
fn private_networks_translate_validation_and_lifecycle_but_keep_provider_details() {
    with_lang(Lang::De, || {
        assert!(tr("Enter a managed 16-digit ZeroTier network ID").contains("16-stellige"));
        assert!(tr("Play over the internet is off").contains("ausgeschaltet"));
        assert_eq!(tr("SDK 4711"), "SDK 4711");
    });
}

#[test]
fn english_is_the_literal_and_german_is_looked_up() {
    assert_eq!(translate(Lang::En, "Add PC"), "Add PC");
    assert_eq!(translate(Lang::De, "Add PC"), "PC hinzufügen");
    assert_eq!(translate(Lang::De, "Frame limiter"), "Bildratenbegrenzer");
    assert_eq!(translate(Lang::En, "Frame limiter"), "Frame limiter");
    assert!(
        Lang::De.texts().any(|t| t == "Bildratenbegrenzer"),
        "fonts see the full table"
    );
    assert_eq!(
        translate(Lang::De, "text nobody translated"),
        "text nobody translated"
    );
    with_lang(Lang::De, || assert_eq!(tr("Cancel"), "Abbrechen"));
    assert_eq!(
        tr("Cancel"),
        "Cancel",
        "another test's language does not leak"
    );
}

#[test]
fn placeholders_are_filled_in_order_or_by_index() {
    assert_eq!(fill("{} of {}", &[&1, &"two"]), "1 of two");
    assert_eq!(fill("{1} von {0}", &[&"a", &"b"]), "b von a");
    assert_eq!(fill("{{}} {}", &[&5]), "{} 5");
    assert_eq!(fill("no holes", &[&1]), "no holes");
    assert_eq!(fill("{}", &[]), "");
    assert_eq!(
        fill("{10}", &[&0, &1, &2, &3, &4, &5, &6, &7, &8, &9, &"ten"]),
        "ten"
    );
    assert_eq!(
        fill("{bad} and {1a} and {}", &[&"first", &"second", &"third"]),
        "first and second and third"
    );
    assert_eq!(
        fill("{999999999999999999999999999999}", &[&"fallback"]),
        "fallback"
    );
    with_lang(Lang::De, || {
        assert_eq!(trf("Remove {}?", &[&"Büro"]), "Büro entfernen?")
    });
}

#[test]
fn lang_index_matches_langs_table_in_constant_time() {
    assert_eq!(Lang::all().count(), LANGS.len());
    for (expected_idx, &(lang, ..)) in LANGS.iter().enumerate() {
        assert_eq!(
            lang.index(),
            expected_idx,
            "{lang:?} discriminant must match LANGS order"
        );
        assert_eq!(LANGS[lang.index()].0, lang);
    }
}

#[test]
fn the_language_setting_follows_the_system_only_on_auto() {
    let system = vec!["nl-nl".to_owned(), "de-at".to_owned(), "en".to_owned()];
    assert_eq!(
        resolve(Language::System, &system),
        Lang::De,
        "the first language Nightjar has"
    );
    assert_eq!(
        resolve(Language::System, &["nl".to_owned()]),
        Lang::En,
        "else English"
    );
    assert_eq!(resolve(Language::System, &[]), Lang::En);
    assert_eq!(resolve(Language::English, &system), Lang::En);
    assert_eq!(resolve(Language::German, &[]), Lang::De);
}

// ---- The table against the sources. ----

mod sources;
use sources::{marked_only, sources as ui_sources};

/// Names the strings only iOS shows, such as what Siri listens for.
const IOS_PACKAGE: &str = include_str!("../../../desktop/package-ios.py");
/// Samsung Tizen TV UI strings translated through the shared tables.
const TIZEN_APP: &str = include_str!("../../../../tizen/app/tv-app.js");

/// The source before its test module: a `#[cfg(test)]` on a single item (a test-only helper)
/// does not end it, or the production code after the helper would go unscanned.
fn production(source: &str) -> &str {
    let mut from = 0;
    while let Some(at) = source[from..].find("#[cfg(test)]") {
        let start = from + at;
        from = start + "#[cfg(test)]".len();
        let mut rest = source[from..].trim_start();
        // Attributes between it and the item (`#[path = ...]`, `#[allow(...)]`).
        while rest.starts_with("#[") {
            let Some(end) = rest.find(']') else { break };
            rest = rest[end + 1..].trim_start();
        }
        if rest.starts_with("mod ")
            || rest.starts_with("pub mod ")
            || rest.starts_with("pub(crate) mod ")
        {
            return &source[..start];
        }
    }
    source
}

/// The string literal starting at `text[0] == '"'`: its value and the length it took.
fn literal(text: &str) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = text.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, at + 1)),
            // Rust folds CRLF in source into LF. Keep offsets in the original bytes.
            '\r' if text.as_bytes().get(at + 1) == Some(&b'\n') => {}
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                'u' => {
                    let _ = chars.next(); // {
                    let mut hex = String::new();
                    for (_, d) in chars.by_ref() {
                        if d == '}' {
                            break;
                        }
                        hex.push(d);
                    }
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                // A backslash at the end of a line joins it to the next, without the indent.
                '\n' | '\r' => {
                    let mut peek = text[at + 2..].char_indices().peekable();
                    let mut skipped = 0;
                    while let Some((i, w)) = peek.peek().copied() {
                        if w.is_whitespace() {
                            skipped = i + w.len_utf8();
                            peek.next();
                        } else {
                            break;
                        }
                    }
                    for _ in 0..skipped_chars(&text[at + 2..], skipped) {
                        chars.next();
                    }
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

fn skipped_chars(text: &str, bytes: usize) -> usize {
    text[..bytes].chars().count()
}

/// The length of the char literal at the start of `text` (which begins with `'`), or None
/// for a lifetime.
fn char_literal_len(text: &str) -> Option<usize> {
    let mut chars = text.chars();
    chars.next();
    match chars.next()? {
        '\\' => text.get(3..)?.find('\'').map(|end| end + 4),
        c => text
            .get(1 + c.len_utf8()..)?
            .starts_with('\'')
            .then_some(c.len_utf8() + 2),
    }
}

/// A source without its comments (blanked, so offsets and lines stay), and every string
/// literal in it with the offset of its opening quote.
struct Lexed {
    code: String,
    literals: Vec<(usize, String)>,
}

fn lex(source: &str) -> Lexed {
    let text = production(source);
    let bytes = text.as_bytes();
    let mut code = String::with_capacity(text.len());
    let mut literals = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let rest = &text[i..];
            let end = rest.find('\n').unwrap_or(rest.len());
            code.extend(std::iter::repeat_n(' ', end));
            i += end;
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let rest = &text[i..];
            let end = rest.find("*/").map_or(rest.len(), |e| e + 2);
            for ch in rest[..end].chars() {
                if ch == '\n' {
                    code.push('\n');
                } else {
                    code.extend(std::iter::repeat_n(' ', ch.len_utf8()));
                }
            }
            i += end;
        } else if b == b'"' {
            let rest = &text[i..];
            let used = match literal(rest) {
                Some((value, used)) => {
                    literals.push((i, value));
                    used
                }
                None => 1,
            };
            code.push_str(&rest[..used]);
            i += used;
        } else if b == b'\'' {
            let rest = &text[i..];
            let used = char_literal_len(rest).unwrap_or(1);
            code.push_str(&rest[..used]);
            i += used;
        } else if b.is_ascii() {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let next = bytes[i];
                if !next.is_ascii() || matches!(next, b'/' | b'"' | b'\'') {
                    break;
                }
                i += 1;
            }
            code.push_str(&text[start..i]);
        } else {
            let ch = text[i..].chars().next().unwrap();
            code.push(ch);
            i += ch.len_utf8();
        }
    }
    Lexed { code, literals }
}

/// The arguments of a call: `after` is the text right after its opening parenthesis.
fn split_args(after: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let (mut depth, mut start, mut i) = (0i32, 0, 0);
    while i < after.len() {
        let rest = &after[i..];
        let Some(c) = rest.chars().next() else { break };
        match c {
            '"' => {
                i += literal(rest).map_or(1, |(_, used)| used);
                continue;
            }
            '\'' => {
                i += char_literal_len(rest).unwrap_or(1);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            ',' if depth == 0 => {
                args.push(&after[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    if !after[start..i.min(after.len())].trim().is_empty() {
        args.push(&after[start..i.min(after.len())]);
    }
    args
}

/// Helpers that translate their text arguments themselves, and how many of the arguments
/// after the prefix are text: call sites pass the English literal.
const HELPERS: [(&str, usize); 15] = [
    ("plain_button(", 1),
    ("quiet_button(", 1),
    ("danger_button(", 1),
    ("rows.section(", 1),
    ("rows.group(", 1),
    ("primary_button(", 1),
    ("text_button(", 1),
    ("header_button(", 1),
    ("chip(", 1),
    ("state_chip(", 1),
    ("link_button(", 1),
    ("section(", 1),
    ("section_at(", 1),
    ("row(", 2),
    ("setting_row(", 2),
];

/// The text arguments of the helper call that `prefix` starts at `start` in `code`.
/// Handles both single-line and multiline rustfmt-wrapped calls.
fn helper_args<'a>(code: &'a str, prefix: &str, start: usize) -> Vec<&'a str> {
    let args = split_args(&code[start + prefix.len()..]);
    if args.first().map(|arg| arg.trim()) != Some("ui") {
        return Vec::new();
    }
    // `setting_row(ui, s, layer, &["key"], "Label", "Description", ...)`
    let skip = if prefix == "setting_row(" { 4 } else { 1 };
    args.into_iter().skip(skip).collect()
}

fn offset_in(code: &str, part: &str) -> usize {
    part.as_ptr() as usize - code.as_ptr() as usize
}

fn line_of(code: &str, at: usize) -> usize {
    code[..at].matches('\n').count() + 1
}

/// A call starts at `start`, not as the tail of a longer name or a method of something.
fn starts_call(code: &str, start: usize) -> bool {
    let before = code[..start].chars().next_back();
    !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

struct Marked {
    file: &'static str,
    text: String,
    line: usize,
    /// Where the literal starts in the lexed source.
    at: usize,
}

/// Every literal inside `tr(...)`, `trf(...)` and `en(...)`, and the text arguments of the
/// translating helpers.
fn marked() -> &'static [Marked] {
    static MARKED: std::sync::OnceLock<Vec<Marked>> = std::sync::OnceLock::new();
    MARKED.get_or_init(|| {
        let mut found = Vec::new();
        for (file, source) in ui_sources().iter().chain(marked_only().iter()) {
            let file = file.as_str();
            let source = source.as_str();
            let lexed = lex(source);
            let code = lexed.code.as_str();
            for call in ["tr(", "trf(", "en("] {
                let mut from = 0;
                while let Some(at) = code[from..].find(call) {
                    let start = from + at;
                    from = start + call.len();
                    if !starts_call(code, start) {
                        continue;
                    }
                    let tail = code[from..].trim_start();
                    if tail.starts_with('"')
                        && let Some((text, _)) = literal(tail)
                    {
                        found.push(Marked {
                            file,
                            text,
                            line: line_of(code, start),
                            at: offset_in(code, tail),
                        });
                    }
                }
            }
            for (prefix, count) in HELPERS {
                let mut from = 0;
                while let Some(at) = code[from..].find(prefix) {
                    let start = from + at;
                    from = start + prefix.len();
                    if !starts_call(code, start) {
                        continue;
                    }
                    for arg in helper_args(code, prefix, start).into_iter().take(count) {
                        let arg = arg.trim();
                        // A row without a name gives an empty one, which says nothing.
                        if arg.starts_with('"')
                            && let Some((text, _)) = literal(arg)
                            && !text.is_empty()
                        {
                            found.push(Marked {
                                file,
                                text,
                                line: line_of(code, start),
                                at: offset_in(code, arg),
                            });
                        }
                    }
                }
            }
        }
        found
    })
}

#[test]
fn literal_reader_handles_escapes_and_line_joins() {
    assert_eq!(literal("\"a\\nb\" rest").unwrap().0, "a\nb");
    assert_eq!(literal("\"a\r\nb\" rest").unwrap(), ("a\nb".to_owned(), 6));
    assert_eq!(literal("\"say \\\"hi\\\"\"").unwrap().0, "say \"hi\"");
    assert_eq!(literal("\"one \\\n      two\"").unwrap().0, "one two");
    assert_eq!(literal("\"one \\\r\n      two\"").unwrap().0, "one two");
    assert_eq!(literal("\"\\u{b7}\"").unwrap().0, "\u{b7}");
}

#[test]
fn the_lexer_blanks_comments_and_keeps_strings() {
    let lexed = lex("a(\"x // y\", '\"'); // tr(\"gone\")\n/* tr(\"also\") */ b<'a>(\"z\")");
    assert!(
        !lexed.code.contains("gone") && !lexed.code.contains("also"),
        "{}",
        lexed.code
    );
    assert_eq!(
        lexed
            .literals
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>(),
        ["x // y", "z"]
    );
    assert_eq!(lexed.code.lines().count(), 2, "lines stay where they were");
    assert_eq!(
        split_args("\"a, b\", f(1, 2), ','), tail"),
        ["\"a, b\"", " f(1, 2)", " ','"]
    );
}

/// Completeness and stale-key checks are enforced at beta/release cut (`RUBYLIGHT_I18N_CUT=1`)
/// so feature branches carry English only and never conflict in the 14 locale tables.
fn i18n_cut_strict() -> bool {
    std::env::var("RUBYLIGHT_I18N_CUT").as_deref() == Ok("1")
}

#[test]
fn every_marked_text_has_an_entry_in_every_language() {
    let marked = marked();
    if !i18n_cut_strict() {
        assert!(!marked.is_empty(), "UI source scan must find marked texts");
        return;
    }
    for (lang, ..) in &LANGS[1..] {
        let table = lookup(*lang);
        let missing: Vec<String> = marked
            .iter()
            .filter(|m| !table.contains_key(m.text.as_str()))
            .map(|m| format!("{}:{}: {:?}", m.file, m.line, m.text))
            .collect();
        assert!(
            missing.is_empty(),
            "no {lang:?} for:\n{}",
            missing.join("\n")
        );
    }
}

/// Texts a language may leave in English: names, key caps, units and loanwords. Any other
/// entry that equals its English is a label nobody translated ("Back" shipped that way).
const SAME_IN_ENGLISH: &[&str] = &[
    "Version",
    "Tablet",
    "Handheld",
    "TV",
    "Idea",
    "Computer",
    "Xbox",
    "PlayStation",
    "Nintendo",
    "HDR",
    "CPU",
    "GPU",
    "Guide",
    "Start",
    "Zoom",
    "Radeon Anti-Lag",
    "Radeon Chill",
    "Radeon Boost",
    "Radeon Image Sharpening",
    "Enhanced Sync",
    "Frame Rate Target Control",
    "AMD Fluid Motion Frames",
    "Radeon Super Resolution",
    "Rubylight {}",
    "NVIDIA GameStream",
    "Nightjar {}",
    "{} %",
    "Ctrl",
    "Num Lock",
    "Print Screen",
    "Scroll Lock",
    "Shift",
    "Ctrl+F",
    "V-Sync",
    "{} ms",
    "{} fps",
    "{} Mbps",
    "{} nits",
    "OK",
    "Share / Misc",
    "PIN",
    "Co-op",
    "Enter",
    "Del",
    "{} s",
    "{} min",
    "Stereo",
    "Codec",
    "Back / Select",
    "Software",
    "Video",
    "Audio",
    "Jitter",
    "Offline",
    "PCs",
    "Streaming",
    "App",
    "Relay (DERP)",
    "Store",
    "Bitrate",
    "Debug",
    "Headset",
    "Overlay",
    "Frame pacing",
    "Mouse",
    "Display ({} Hz)",
    "X / West",
    "Paddle 1",
    "Paddle 2",
    "Paddle 3",
    "Paddle 4",
    "Type",
    "Options",
    "Axes",
    "Compact",
    "Micro",
    "Direct",
    "{} minutes",
    "Passphrase",
    "Password",
    "Home",
    "Upscaling",
    "Folder",
    "Layout",
    "Logs",
    "Link",
    "5.1 surround",
    "7.1 surround",
    "7.1.4 surround",
    "Game Bar",
    "Collection",
    "Online",
    "Desktop",
    "Renderer",
    "PC",
    "Low Latency Mode",
    "Smooth Motion",
    "PyroWave",
    "USB",
    "Decoder",
    "Image",
    "System",
    "Frame Warp",
    "RTX HDR",
    "RTX Video",
    "Online · {}",
    "Internet (IPv6)",
    "Controller",
    "Details",
    "Standard",
    "Normal",
    "Genre",
    "Genres",
    "{} h",
    "Vibration",
    "Installation",
    "Wake-on-LAN",
    "Trackpad",
    "Touchpad",
    "Multi-touch",
    "Steam Controller",
    "Xbox One",
    "Xbox 360 (ViGEmBus)",
    "DualShock 4",
    "DualSense (USB/IP)",
    "Switch 2 Pro (USB/IP)",
    "DualShock 4 (ViGEmBus)",
    "Cover {}",
    // The stream overlay's units and loanwords, as Android's translations keep them.
    "{} ms RTT",
    "Host:",
    "Client",
    "warm",
    "{} W",
    "{} px/s",
    " · software",
    "{} capture",
    "encoder {}%",
    "PC CPU",
    "PC GPU",
    "PC GPU {}",
    "{}-bit",
    "Monitor {}",
    "Monitor: {}",
];

#[test]
fn no_table_leaves_a_label_in_english() {
    for (lang, ..) in &LANGS[1..] {
        let untranslated: Vec<&str> = lang
            .entries()
            .filter(|(english, text)| english == text && !SAME_IN_ENGLISH.contains(english))
            .map(|e| e.0)
            .collect();
        assert!(
            untranslated.is_empty(),
            "the {lang:?} table leaves these in English: {untranslated:?}"
        );
    }
}

/// A test-only helper above `Decoder::replace_refused` hid its notices from the scan, so their
/// translations counted as unused.
#[test]
fn a_test_only_item_does_not_end_the_scanned_source() {
    let source = "fn a() {}\n#[cfg(test)]\nfn helper() {}\nfn b() { tr(\"kept\"); }\n#[cfg(test)]\n#[path = \"x.rs\"]\nmod tests;\nfn c() {}";
    let scanned = production(source);
    assert!(
        scanned.contains("tr(\"kept\")") && scanned.contains("fn helper"),
        "{scanned}"
    );
    assert!(
        !scanned.contains("mod tests") && !scanned.contains("fn c"),
        "{scanned}"
    );
    assert_eq!(
        production("fn a() {}\n#[cfg(test)]\nmod tests {}"),
        "fn a() {}\n"
    );
    assert_eq!(production("fn a() {}"), "fn a() {}");
}

#[test]
fn every_table_is_clean() {
    let ios = IOS_PACKAGE
        .lines()
        .filter(|line| {
            line.starts_with("SHORTCUT_TITLES = ") || line.starts_with("SHORTCUT_PHRASES = ")
        })
        .flat_map(|line| line.split('"').skip(1).step_by(2));
    let mut tizen_keys = Vec::new();
    let mut scan = TIZEN_APP;
    while let Some(idx) = scan.find("t(") {
        let before = scan[..idx].chars().next_back();
        scan = &scan[idx + 2..];
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let rest = scan.trim_start();
        if let Some(after_quote) = rest.strip_prefix('\'')
            && let Some(end) = after_quote.find('\'')
        {
            tizen_keys.push(&after_quote[..end]);
            scan = &after_quote[end + 1..];
        }
    }
    let used: std::collections::HashSet<&str> = marked()
        .iter()
        .map(|m| m.text.as_str())
        .chain(ios)
        .chain(tizen_keys)
        .collect();
    for (lang, ..) in &LANGS[1..] {
        let mut seen = std::collections::HashSet::new();
        for (english, text) in lang.entries() {
            assert!(
                seen.insert(english),
                "{english:?} is in the {lang:?} table twice"
            );
            assert!(
                !english.trim().is_empty() && !text.trim().is_empty(),
                "{english:?} has an empty side in {lang:?}"
            );
            let (e, t) = (placeholders(english), placeholders(text));
            let sorted = |p: &[(usize, bool)]| {
                let mut indexes: Vec<usize> = p.iter().map(|p| p.0).collect();
                indexes.sort_unstable();
                indexes
            };
            assert_eq!(
                sorted(&e),
                sorted(&t),
                "{{}} differ in {lang:?} {english:?}"
            );
            // With several placeholders a translation may need another order, so it names
            // the English argument each one shows: {0}, {1}, ...
            if e.len() > 1 {
                assert!(
                    t.iter().all(|p| p.1),
                    "several placeholders need {{0}}, {{1}}, ... in {lang:?}: {english:?}"
                );
            }
            assert_eq!(
                english.starts_with(' '),
                text.starts_with(' '),
                "leading space differs in {lang:?} {english:?}"
            );
            assert_eq!(
                english.ends_with('\n'),
                text.ends_with('\n'),
                "trailing newline differs in {lang:?} {english:?}"
            );
            assert_eq!(
                english.matches('\n').count(),
                text.matches('\n').count(),
                "line breaks differ in {lang:?} {english:?}"
            );
        }
        if i18n_cut_strict() {
            let unused: Vec<&str> = lang
                .entries()
                .map(|(e, _)| e)
                .filter(|e| !used.contains(*e))
                .collect();
            assert!(
                unused.is_empty(),
                "{lang:?} entries no source uses (renamed English text?):\n{}",
                unused.join("\n")
            );
        }
    }
}

#[test]
fn every_language_can_be_chosen_in_the_settings() {
    assert_eq!(Language::ALL[0], Language::System);
    let offered: Vec<Lang> = Language::ALL.iter().filter_map(|l| chosen(*l)).collect();
    assert_eq!(
        offered,
        LANGS.map(|l| l.0),
        "the settings list every language once, in order"
    );
}

#[test]
fn the_system_code_picks_the_language_and_script() {
    for code in [
        "zh-CN",
        "zh_CN",
        "zh-Hans",
        "zh-Hans-CN",
        "zh-SG",
        "zh",
        "zh-Hans-HK",
    ] {
        assert_eq!(from_code(code), Some(Lang::ZhHans), "{code}");
    }
    for code in [
        "zh-TW",
        "zh_TW",
        "zh-Hant",
        "zh-Hant-TW",
        "zh-HK",
        "zh-MO",
        "zh-Hant-CN",
    ] {
        assert_eq!(from_code(code), Some(Lang::ZhHant), "{code}");
    }
    assert_eq!(from_code("pt-BR"), Some(Lang::PtBr));
    assert_eq!(from_code("pt_br"), Some(Lang::PtBr));
    assert_eq!(from_code("vi-VN"), Some(Lang::Vi));
    assert_eq!(
        resolve(Language::System, &["zh-tw".to_owned(), "en-us".to_owned()]),
        Lang::ZhHant
    );
    assert_eq!(from_code("de-AT"), Some(Lang::De));
    assert_eq!(from_code("en_US"), Some(Lang::En));
    assert_eq!(from_code("nl"), None);
    assert_eq!(from_code(""), None);
    for lang in LANGS.map(|l| l.0) {
        assert_eq!(
            from_code(LANGS[lang.index()].1),
            Some(lang),
            "{lang:?} answers to its own code"
        );
    }
}

#[test]
fn no_shown_text_says_experimental_in_any_language() {
    // Features ship plainly (ux/labels.md); setting keys such as experimental_packed_444 are not text.
    let all_marked = marked();
    let says = |text: &str| text.to_lowercase().contains("experiment");
    let labelled: Vec<&str> = all_marked
        .iter()
        .map(|m| m.text.as_str())
        .filter(|t| says(t))
        .collect();
    assert!(
        labelled.is_empty(),
        "English text says Experimental:\n{}",
        labelled.join("\n")
    );
    // The word in each language, as its Android translation would say it.
    let words = [
        "experiment",
        "expérimental",
        "sperimental",
        "eksperyment",
        "эксперимент",
        "експеримент",
        "deneysel",
        "実験",
        "실험",
        "实验",
        "實驗",
    ];
    for (lang, ..) in &LANGS[1..] {
        let found: Vec<&str> = lang
            .entries()
            .map(|(_, t)| t)
            .filter(|t| {
                let lower = t.to_lowercase();
                words.iter().any(|w| lower.contains(w))
            })
            .collect();
        assert!(
            found.is_empty(),
            "{lang:?} text says Experimental:\n{}",
            found.join("\n")
        );
    }
    let shown =
        |file: &str, text: &str| all_marked.iter().any(|m| m.file == file && m.text == text);
    for (file, text) in [
        ("stream_menu.rs", "Send clipboard"),
        ("stream_menu.rs", "Get clipboard"),
        ("stream_menu.rs", "Overlay & diagnostics"),
        ("ui/pages.rs", "Shared folders"),
        ("ui/settings/video_sections.rs", "4:4:4 full color"),
        ("ui/pages.rs", "Co-op"),
        (
            "ui/settings/controls_sections.rs",
            "Seamless network roaming",
        ),
        ("ui/usb_devices.rs", "Use on PC"),
    ] {
        assert!(shown(file, text), "{file} shows {text:?}");
    }
}

#[test]
fn no_shown_text_names_a_mod() {
    // Nightjar never names a mod (GPL-3.0 section 7(e)); the co-op page says co-op.
    let names = |text: &str| text.contains("Nucleus");
    let english: Vec<&str> = marked()
        .iter()
        .map(|m| m.text.as_str())
        .filter(|t| names(t))
        .collect();
    assert!(
        english.is_empty(),
        "English text names a mod:\n{}",
        english.join("\n")
    );
    for (lang, ..) in &LANGS[1..] {
        let found: Vec<&str> = lookup(*lang)
            .values()
            .copied()
            .filter(|t| names(t))
            .collect();
        assert!(
            found.is_empty(),
            "{lang:?} text names a mod:\n{}",
            found.join("\n")
        );
    }
}

#[test]
fn placeholders_report_order_and_form() {
    assert_eq!(placeholders("{} of {}"), [(0, false), (1, false)]);
    assert_eq!(placeholders("{1} von {0} {{}}"), [(1, true), (0, true)]);
}

/// The last argument of a call.
const LAST: usize = usize::MAX;

/// Calls that draw text, and which argument is the text. A bare literal there is untranslated.
const TEXT_CALLS: [(&str, usize); 32] = [
    ("RichText::new(", 0),
    ("Label::new(", 0),
    ("Button::new(", 0),
    ("Checkbox::new(", LAST),
    (".label(", 0),
    (".colored_label(", 1),
    (".weak(", 0),
    (".small(", 0),
    (".strong(", 0),
    (".monospace(", 0),
    (".heading(", 0),
    (".hint_text(", 0),
    (".on_hover_text(", 0),
    (".on_disabled_hover_text(", 0),
    (".selected_text(", 0),
    (".button(", 0),
    (".menu_button(", 0),
    (".collapsing(", 0),
    ("CollapsingHeader::new(", 0),
    ("Window::new(", 0),
    (".message(", 0),
    (".message(", LAST),
    // `painter.text(pos, align, "text", font, color)`
    (".text(", 2),
    ("show_toast(", 0),
    // `selectable_value(&mut v, VALUE, "text")`, `.checkbox(&mut v, "text")`
    ("selectable_value(", LAST),
    ("selectable_label(", LAST),
    (".radio_value(", LAST),
    (".checkbox(", LAST),
    (".toggle_value(", LAST),
    (".link(", 0),
    (".hyperlink_to(", 0),
    (".on_hover_text_at_pointer(", 0),
];

/// The stream code is read for its toasts only.
const STREAM_CALLS: [(&str, usize); 1] = [("show_toast(", 0)];

/// Literals that are the same in every language: names, key chords, codec names.
const SAME_EVERYWHERE: [&str; 10] = [
    "Nightjar",
    "Steam Deck",
    "CTRL + ALT + DELETE",
    "H.264",
    "HEVC",
    "AV1",
    "PyroWave 4:2:0",
    "PyroWave 4:4:4",
    "English",
    "Deutsch",
];

/// Whether a bare literal needs no translation: a symbol, an example, a format string that
/// is all placeholders, or in the list above.
fn same_everywhere(text: &str) -> bool {
    let (mut letters, mut inside) = (0, false);
    for c in text.chars() {
        match c {
            '{' => inside = true,
            '}' => inside = false,
            c if !inside && c.is_alphabetic() => letters += 1,
            _ => {}
        }
    }
    SAME_EVERYWHERE.contains(&text) || letters < 2
}

/// The bare literal a UI call starts at `text`, which begins with the quote.
fn bare(text: &str) -> Option<String> {
    literal(text)
        .map(|(t, _)| t)
        .filter(|t| !same_everywhere(t))
}

/// The bare literals a text argument is made of: the literal itself, the format string of a
/// `format!`, or the literals an `if` picks between.
fn bare_in(arg: &str) -> Vec<String> {
    let arg = arg.trim().trim_start_matches('&').trim_start();
    if arg.starts_with('"') {
        return bare(arg).into_iter().collect();
    }
    if let Some(rest) = arg.strip_prefix("format!(") {
        return split_args(rest)
            .first()
            .map(|first| bare_in(first))
            .unwrap_or_default();
    }
    if arg.starts_with("if ") {
        let mut out = Vec::new();
        for (at, _) in arg.match_indices('{') {
            let tail = arg[at + 1..].trim_start();
            if tail.starts_with('"') {
                out.extend(bare(tail));
            }
        }
        return out;
    }
    Vec::new()
}

/// `file:line: text` for every bare literal in the text argument of one of `calls`.
fn bare_texts_in(file: &str, code: &str, calls: &[(&str, usize)]) -> Vec<String> {
    let mut found = Vec::new();
    for (call, which) in calls {
        for (start, _) in code.match_indices(call) {
            let args = split_args(&code[start + call.len()..]);
            let arg = if *which == LAST {
                args.last()
            } else {
                args.get(*which)
            };
            for text in arg.map(|arg| bare_in(arg)).unwrap_or_default() {
                found.push(format!("{file}:{}: {text:?}", line_of(code, start)));
            }
        }
    }
    found
}

/// `file:line: text` for every bare literal in the text argument of one of `calls`.
fn bare_texts(file: &str, source: &str, calls: &[(&str, usize)]) -> Vec<String> {
    let lexed = lex(source);
    bare_texts_in(file, &lexed.code, calls)
}

#[test]
fn no_text_is_left_in_the_ui_code() {
    let mut found = Vec::new();
    for (file, source) in ui_sources() {
        let lexed = lex(source);
        found.extend(bare_texts_in(file, &lexed.code, &TEXT_CALLS));
        // A formatted text passed to a helper is looked up as a whole and never found.
        for (prefix, count) in HELPERS {
            for (start, _) in lexed.code.match_indices(prefix) {
                if !starts_call(&lexed.code, start) {
                    continue;
                }
                for arg in helper_args(&lexed.code, prefix, start)
                    .into_iter()
                    .take(count)
                {
                    if arg
                        .trim_start()
                        .trim_start_matches('&')
                        .starts_with("format!(")
                        && !bare_in(arg).is_empty()
                    {
                        found.push(format!(
                            "{file}:{}: format! in {}",
                            line_of(&lexed.code, start),
                            prefix.trim_end_matches('(')
                        ));
                    }
                }
            }
        }
    }
    for (file, source) in marked_only() {
        found.extend(bare_texts(file, source, &STREAM_CALLS));
    }
    found.sort();
    found.dedup();
    assert!(found.is_empty(), "text without tr():\n{}", found.join("\n"));
}

/// What the webOS app says without a translation: the statistics' labels, as in the desktop's
/// overlay, the name the TV pairs with, and details of the TV's libraries.
const TV_IN_ENGLISH: [&str; 15] = [
    "TV buffer",
    "Round trip",
    "PC encode",
    "Frame transfer",
    "Frame size",
    "Measured delay",
    "Frames lost",
    "LG TV (Nightjar)",
    "LG TV (Nightjar Root)",
    "Nightjar Root",
    "NDL stayed in {other:?} after requesting PCM fallback",
    "SDL is shutting down",
    "SDL2 lacks {}: {e}",
    "SDL audio could not start: {}",
    "SDL audio device could not open: {}",
];

/// `line: text` for every literal that reads like a sentence or a label (a capital first, more
/// than one word) and goes neither through a translation nor into the log.
fn untranslated_sentences(source: &str) -> Vec<(usize, String)> {
    let lexed = lex(source);
    lexed
        .literals
        .iter()
        .filter(|(start, text)| {
            let before = lexed.code[..*start].trim_end();
            text.starts_with(char::is_uppercase)
                && text.contains(' ')
                && !["tr(", "trf(", "en(", "logf!(", "expect("]
                    .iter()
                    .any(|call| before.ends_with(call))
        })
        .map(|(start, text)| (line_of(&lexed.code, *start), text.clone()))
        .collect()
}

/// The webOS app hands its texts to toasts, dialogs and events of its own, which no list of calls
/// covers. Most of what it said around a stream was English in every language.
#[test]
fn the_webos_app_says_nothing_in_english_only() {
    let mut found = Vec::new();
    for (file, source) in marked_only()
        .iter()
        .filter(|(file, _)| file.starts_with("webos/"))
    {
        for (line, text) in untranslated_sentences(source) {
            if !TV_IN_ENGLISH.contains(&text.as_str()) {
                found.push(format!("{file}:{line}: {text:?}"));
            }
        }
    }
    assert!(found.is_empty(), "text without tr():\n{}", found.join("\n"));
    let caught = untranslated_sentences(
        "self.toast(\"Not here.\".into()); logf!(\"Not shown.\"); tr(\"Is fine.\"); f(\"an_id\");",
    );
    assert_eq!(caught, [(1, "Not here.".to_owned())]);
}

#[test]
fn the_scan_finds_what_it_is_meant_to_find() {
    let found = |code: &str| bare_texts("t.rs", code, &TEXT_CALLS);
    assert_eq!(found("ui.colored_label(ERROR, \"Broken\");").len(), 1);
    assert_eq!(
        found("ui.label(\n    RichText::new(\n        \"Broken\"));").len(),
        1
    );
    assert_eq!(found("ui.add(Label::new(\"Broken\"));").len(), 1);
    assert_eq!(found("painter.text(p, A, \"Broken\", f, c);").len(), 1);
    assert_eq!(found("ui.radio_value(&mut v, 1, \"Broken\");").len(), 1);
    assert_eq!(found("r.on_disabled_hover_text(\"Broken\");").len(), 1);
    assert_eq!(found("ui.label(format!(\"Broken {}\", x));").len(), 1);
    assert_eq!(
        found("show_toast(if a { \"One\" } else { \"Two\" });").len(),
        2
    );
    assert!(
        found("ui.label(tr(\"Fine\")); ui.small(format!(\"{}\", x)); // ui.label(\"x\")")
            .is_empty()
    );
    assert!(found("ui.label(trf(\"Fine {}\", &[&x])); ui.label(\"1:2\");").is_empty());
    let multi_row = "row(\n    ui,\n    \"Title\",\n    \"Detail\",\n    |ui| {},\n)";
    assert_eq!(
        helper_args(multi_row, "row(", 0)
            .into_iter()
            .take(2)
            .map(str::trim)
            .collect::<Vec<_>>(),
        ["\"Title\"", "\"Detail\""]
    );
    let multi_setting = "setting_row(\n    ui,\n    s,\n    rows,\n    &[\"key\"],\n    \"Label\",\n    \"Help\",\n    |ui, s| {},\n)";
    assert_eq!(
        helper_args(multi_setting, "setting_row(", 0)
            .into_iter()
            .take(2)
            .map(str::trim)
            .collect::<Vec<_>>(),
        ["\"Label\"", "\"Help\""]
    );
    assert!(helper_args("row(other, \"NotUi\", \"Skip\")", "row(", 0).is_empty());
}

#[test]
fn windows_and_headers_keep_their_ids_across_languages() {
    // egui derives a window's or header's id from its title, so a translated title would give
    // each language its own saved state (and shift the focus when the language changes).
    let mut found = Vec::new();
    for (file, source) in ui_sources().iter().chain(marked_only().iter()) {
        let lexed = lex(source);
        for pattern in ["Window::new(", "CollapsingHeader::new("] {
            for (at, _) in lexed.code.match_indices(pattern) {
                let call = lexed.code[at..].split(".show(").next().unwrap_or("");
                if !call.contains(".id(") && !call.contains(".id_salt(") {
                    found.push(format!("{file}:{}: {pattern}", line_of(&lexed.code, at)));
                }
            }
        }
        for (at, _) in lexed.code.match_indices("from_label(") {
            found.push(format!(
                "{file}:{}: ComboBox::from_label takes its id from the label",
                line_of(&lexed.code, at)
            ));
        }
    }
    assert!(
        found.is_empty(),
        "give these an explicit id:
{}",
        found.join(
            "
"
        )
    );
    let source = lex("egui::Window::new(tr(\"T\")).anchor(a).show(&ctx, |ui| {});").code;
    assert!(
        !source.split(".show(").next().unwrap().contains(".id("),
        "the check can fail"
    );
}

#[test]
fn match_arm_texts_in_radeon_go_through_en() {
    let mut found = Vec::new();
    for (file, source) in ui_sources().iter().filter(|(file, _)| file == "radeon.rs") {
        let lexed = lex(source);
        for (at, _) in lexed.code.match_indices("=> ") {
            let tail = lexed.code[at + 3..].trim_start();
            if tail.starts_with('"') && bare(tail).is_some() {
                found.push(format!(
                    "{file}:{}: {}",
                    line_of(&lexed.code, at),
                    tail.lines().next().unwrap_or("")
                ));
            }
        }
    }
    assert!(
        found.is_empty(),
        "match arms with a bare text, wrap it in en():\n{}",
        found.join("\n")
    );
}

#[test]
fn a_translated_text_is_not_used_bare() {
    // The catch-all: whatever call it is in, a literal that has a German entry and is not in
    // tr(), trf(), en() or a helper's text argument would show in English. This
    // includes the live Debug overlay. Only the copy for reports stays English.
    for file in ["stream/stats.rs", "stream/overlay.rs", "performance.rs"] {
        assert!(
            ui_sources().iter().any(|(name, _)| name == file),
            "{file} must be checked for bare labels"
        );
    }
    let table = lookup(Lang::De);
    let at: std::collections::HashSet<(&str, usize)> =
        marked().iter().map(|m| (m.file, m.at)).collect();
    let mut found = Vec::new();
    for (file, source) in ui_sources() {
        let file = file.as_str();
        let lexed = lex(source);
        for (start, text) in &lexed.literals {
            // `name == "App"` compares; it does not show anything.
            let before = lexed.code[..*start].trim_end();
            if before.ends_with("==") || before.ends_with("!=") {
                continue;
            }
            // Neither does a pattern of a match, nor the name of a folder in a path.
            let after = literal(&lexed.code[*start..])
                .map_or("", |(_, end)| lexed.code[*start + end..].trim_start());
            if after.starts_with("=>")
                || (after.starts_with('|') && !after.starts_with("||"))
                || before.ends_with("folder.join(")
            {
                continue;
            }
            if table.contains_key(text.as_str()) && !at.contains(&(file, *start)) {
                found.push(format!("{file}:{}: {text:?}", line_of(&lexed.code, *start)));
            }
        }
    }
    assert!(
        found.is_empty(),
        "translated text used without tr():\n{}",
        found.join("\n")
    );
}

/// Android names the keys of a stream hotkey as these tables do, so both clients write a chord alike.
#[test]
fn android_names_the_hotkey_keys_as_these_tables_do() {
    let folders = [
        (Lang::En, "values"),
        (Lang::De, "values-de"),
        (Lang::Es, "values-es"),
        (Lang::Fr, "values-fr"),
        (Lang::It, "values-it"),
        (Lang::Ja, "values-ja"),
        (Lang::Ko, "values-ko"),
        (Lang::Pl, "values-pl"),
        (Lang::PtBr, "values-pt-rBR"),
        (Lang::Ru, "values-ru"),
        (Lang::Tr, "values-tr"),
        (Lang::Uk, "values-uk"),
        (Lang::Vi, "values-vi"),
        (Lang::ZhHans, "values-zh-rCN"),
        (Lang::ZhHant, "values-zh-rTW"),
    ];
    assert_eq!(folders.len(), LANGS.len());
    let res = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/main/res");
    for (lang, folder) in folders {
        let path = res.join(folder).join("strings_stream_hotkeys.xml");
        let xml =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for (name, key) in [
            ("ctrl", "Ctrl"),
            ("shift", "Shift"),
            ("enter", "Enter"),
            ("del", "Del"),
        ] {
            let open = format!("<string name=\"key_cap_{name}\">");
            let start = xml
                .find(&open)
                .unwrap_or_else(|| panic!("{folder} has no key_cap_{name}"))
                + open.len();
            let android = &xml[start..start + xml[start..].find("</string>").unwrap()];
            assert_eq!(android, translate(lang, key), "{folder} key_cap_{name}");
        }
    }
}
