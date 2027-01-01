//! A keyboard label must also be valid editor input. Files keep the portable key names.

use crate::strings::tr;
use nightjar_policy::shortcuts;

/// The short English label is shared with the instruction. Other languages
/// use a menu choice here, for example German “Halten” instead of “Halte”.
pub(in crate::ui) fn hold_label() -> &'static str {
    if crate::strings::current() == crate::strings::Lang::En {
        tr("Hold")
    } else {
        tr("Hold down")
    }
}

fn name(key: &str) -> String {
    let Some(code) = shortcuts::key_code(key) else {
        return key.to_owned();
    };
    let label = match code {
        0xba => ";",
        0xbb => "=",
        0xbc => ",",
        0xbd => "-",
        0xbe => ".",
        0xbf => "/",
        0xc0 => "`",
        0xdb => "[",
        0xdc => "\\",
        0xdd => "]",
        0xde => "'",
        0x6a => "Num ×",
        0x6b => "Num +",
        0x6c => "Num ,",
        0x6d => "Num -",
        0x6e => "Num .",
        0x6f => "Num /",
        0x90 => tr("Num Lock"),
        0x91 => tr("Scroll Lock"),
        0x2a => "Print",
        0x0c => tr("Clear"),
        0xa1 | 0xa3 | 0xa5 | 0x5c => {
            return format!("{} ({})", tr(&shortcuts::key_label(key)), tr("Right"));
        }
        _ => return tr(&shortcuts::key_label(key)).to_owned(),
    };
    label.to_owned()
}

pub(in crate::ui) fn chord(keys: &[String]) -> String {
    keys.iter().map(|k| name(k)).collect::<Vec<_>>().join(" + ")
}

fn portable(input: &str) -> String {
    let input = input.trim();
    // A displayed Del means forward delete. Android's portable DEL alias
    // means Backspace, so match displayed names before accepting aliases.
    let lower = input.to_lowercase();
    (0..=0xde)
        .filter_map(shortcuts::try_key_name)
        .find(|key| name(key).to_lowercase() == lower)
        .unwrap_or_else(|| input.to_owned())
}

pub(in crate::ui) fn parse(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (key, next) = if rest == "+" {
            ("EQUALS", None)
        } else if let Some((before, after)) = rest.split_once('+') {
            if before.trim().eq_ignore_ascii_case("num") {
                (
                    "NUMPAD_ADD",
                    after
                        .trim_start()
                        .strip_prefix('+')
                        .or_else(|| (!after.trim().is_empty()).then_some("")),
                )
            } else {
                (before, Some(after))
            }
        } else {
            (rest, None)
        };
        keys.push(portable(key));
        let Some(next) = next else { break };
        rest = next.trim();
        if rest.is_empty() {
            keys.push(String::new());
        }
    }
    shortcuts::normalize_keys(&keys).unwrap_or(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::{Lang, with_lang};
    #[test]
    fn every_displayed_key_can_be_edited_and_round_trips() {
        for lang in Lang::all() {
            with_lang(lang, || {
                for key in (0..=0xde).filter_map(shortcuts::try_key_name) {
                    let caption = name(&key);
                    assert_eq!(
                        parse(&caption),
                        std::slice::from_ref(&key),
                        "{lang:?} {key} {caption}"
                    );
                    assert_eq!(parse(&key), [key]);
                }
            });
        }
    }
    #[test]
    fn localized_modifiers_and_punctuation_match_their_portable_names() {
        with_lang(Lang::De, || {
            let keys = parse("CTRL + SHIFT + Z");
            assert_eq!(chord(&keys), "Strg + Umschalt + Z");
            assert_eq!(parse("Strg+Umschalt+z"), keys);
            assert_eq!(chord(&parse("SPACE")), "Leertaste");
            assert_eq!(parse("Strg+["), parse("CTRL + LEFT_BRACKET"));
            assert_eq!(chord(&parse("RIGHT_BRACKET")), "]");
            assert_eq!(parse("Strg++"), parse("CTRL + EQUALS"));
            assert_eq!(parse("Num + + A"), parse("NUMPAD_ADD+A"));
            assert!(shortcuts::normalize_keys(&parse("Ctrl + ")).is_err());
        });
    }
}
