//! The TV's menu language, which "System default" follows. webOS hands a native app no language:
//! it is not among the launch parameters, and the environment is the launcher service's own. webOS
//! keeps it in `localeInfo`, which its settings service answers with and its own app manager reads
//! from a file.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use nightjar_desktop_config::strings::{Lang, from_code, set};

use crate::app::{Event, send_event};
use crate::{gfx, logf};

/// Where webOS keeps `localeInfo` itself.
const LOCALE_FILE: &str = "/var/luna/preferences/localeInfo";
const LONGEST_ANSWER: u64 = 64 * 1024;
/// The settings service answers within milliseconds, or not at all.
const ANSWER_WAIT: Duration = Duration::from_secs(3);

/// Reads the TV's language on a worker; it arrives as [`Event::SystemLanguage`]. Without an answer
/// nothing arrives and the interface stays in the language it has, English at first.
pub fn ask(events: &Sender<Event>) {
    let events = events.clone();
    let _ = std::thread::Builder::new()
        .name("locale".into())
        .spawn(move || {
            if let Some(language) = read() {
                send_event(&events, Event::SystemLanguage(language));
            }
        });
}

/// Speaks the TV's language on the screen of a start that failed, which has no settings to say
/// another one.
pub fn speak() {
    if let Some(lang) = read().as_deref().and_then(from_code) {
        set(lang);
    }
}

fn read() -> Option<String> {
    let found = from_file(Path::new(LOCALE_FILE))
        .map(|language| (language, "its file"))
        .or_else(|| from_service().map(|language| (language, "its settings service")));
    let Some((language, source)) = found else {
        logf!("the TV did not say its language");
        return None;
    };
    logf!("the TV's language is {language}, from {source}");
    Some(readable(language, gfx::tv_can_draw))
}

/// The TV's `language`, or English when no font here has its letters: every word would be boxes,
/// those that lead back to another language too.
fn readable(language: String, can_draw: impl Fn(Lang) -> bool) -> String {
    match from_code(&language) {
        Some(lang) if !can_draw(lang) => {
            let name = lang.english_name();
            logf!("no font on this TV has the letters of {name}: staying in English");
            "en".to_owned()
        }
        _ => language,
    }
}

fn from_file(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    ui_language(&read_answer(file))
}

fn from_service() -> Option<String> {
    ui_language(&ask_webos(
        "luna://com.webos.settingsservice/getSystemSettings",
        r#"{"keys":["localeInfo"]}"#,
    )?)
}

/// What the webOS service at `uri` answers to `request`, asked with webOS's own command for apps
/// without the system's rights.
pub fn ask_webos(uri: &str, request: &str) -> Option<Vec<u8>> {
    ask_webos_timeout(uri, request, ANSWER_WAIT)
}

/// Like [`ask_webos`], with an explicit wall-clock cap on waiting for `luna-send-pub`.
pub fn ask_webos_timeout(uri: &str, request: &str, wait: Duration) -> Option<Vec<u8>> {
    if wait.is_zero() {
        return None;
    }
    let mut child = Command::new("luna-send-pub")
        .args(["-n", "1", uri, request])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| logf!("luna-send-pub could not start: {e}"))
        .ok()?;
    let answer = child.stdout.take()?;
    let Ok(reader) = std::thread::Builder::new().spawn(move || read_answer(answer)) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let until = Instant::now() + wait;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
        let sleep_for = until
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(20));
        if sleep_for.is_zero() {
            break;
        }
        std::thread::sleep(sleep_for);
    }
    // One that still waits for its answer is stopped, which also ends the reader.
    let _ = child.kill();
    let _ = child.wait();
    reader.join().ok()
}

fn read_answer(from: impl Read) -> Vec<u8> {
    let mut answer = Vec::new();
    let _ = from.take(LONGEST_ANSWER).read_to_end(&mut answer);
    answer
}

/// The menus' language in `localeInfo`, as the file or the settings service gives it: `locales.UI`,
/// such as `de-DE` or `zh-Hant-TW`. The other entries are for speech and formats.
fn ui_language(answer: &[u8]) -> Option<String> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let info = answer
        .get("settings")
        .unwrap_or(&answer)
        .get("localeInfo")?;
    let language = info.get("locales")?.get("UI")?.as_str()?.trim();
    let mut parts = language.split(['-', '_']);
    let named = parts.next().is_some_and(|code| {
        (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphabetic())
    });
    let plain = parts.all(|part| {
        (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    (named && plain).then(|| language.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_config::strings::resolve;

    /// What the interface speaks for the TV's `answer` with "System default".
    fn spoken(answer: &str) -> Lang {
        let system: Vec<String> = ui_language(answer.as_bytes()).into_iter().collect();
        resolve(Default::default(), &system)
    }

    #[test]
    fn system_default_follows_the_tvs_menu_language() {
        for (code, lang) in [
            ("de-DE", Lang::De),
            ("de-AT", Lang::De),
            ("en-GB", Lang::En),
            ("pt-BR", Lang::PtBr),
            ("fr-CA", Lang::Fr),
            ("uk-UA", Lang::Uk),
            ("zh-Hans-CN", Lang::ZhHans),
            ("zh-Hant-TW", Lang::ZhHant),
            ("zh-Hant-HK", Lang::ZhHant),
            ("ko_KR", Lang::Ko),
            // Languages Nightjar has no words in.
            ("sv-SE", Lang::En),
            ("fil-PH", Lang::En),
        ] {
            let service = format!(
                r#"{{"settings":{{"localeInfo":{{"clock":"locale","keyboards":["en"],"locales":{{"AUD":"pl-PL","FMT":"es-ES","NLP":"pl-PL","STT":"pl-PL","TV":"it-IT","UI":"{code}"}},"timezone":""}}}},"subscribed":false,"method":"getSystemSettings","returnValue":true}}"#
            );
            assert_eq!(spoken(&service), lang, "{code} from the service");
            let file = format!(
                r#"{{"localeInfo":{{"locales":{{"UI":"{code}","TV":"it-IT"}},"clock":"locale"}},"country":"DEU"}}"#
            );
            assert_eq!(spoken(&file), lang, "{code} from the file");
        }
    }

    #[test]
    fn a_language_the_tv_has_no_letters_for_means_english() {
        let spoken = |code: &str, can_draw: bool| {
            resolve(
                Default::default(),
                &[readable(code.to_owned(), |_| can_draw)],
            )
        };
        for (code, lang) in [
            ("ko-KR", Lang::Ko),
            ("ja-JP", Lang::Ja),
            ("zh-Hans-CN", Lang::ZhHans),
            ("zh-Hant-TW", Lang::ZhHant),
        ] {
            assert_eq!(spoken(code, false), Lang::En, "{code}");
            assert_eq!(spoken(code, true), lang, "{code}");
        }
        // What the TV's folder gives: nothing to draw Korean with, and German needs nothing.
        let empty = |lang| gfx::can_draw(lang, gfx::select_system_fonts(&[], lang));
        assert_eq!(readable("ko-KR".to_owned(), empty), "en");
        assert_eq!(readable("de-DE".to_owned(), empty), "de-DE");
    }

    #[test]
    fn a_missing_or_odd_answer_means_english() {
        for odd in [
            "",
            "not json",
            "{}",
            r#"{"returnValue":false,"errorCode":-1,"errorText":"Denied method call"}"#,
            r#"{"settings":{"localeInfo":null},"returnValue":true}"#,
            r#"{"settings":{"localeInfo":{"locales":{"TV":"de-DE"}}}}"#,
            r#"{"localeInfo":{"locales":{"UI":""}}}"#,
            r#"{"localeInfo":{"locales":{"UI":7}}}"#,
            r#"{"localeInfo":{"locales":{"UI":"C"}}}"#,
            r#"{"localeInfo":{"locales":{"UI":"de-DE; rm"}}}"#,
            r#"{"localeInfo":{"locales":{"UI":"deutsch"}}}"#,
        ] {
            assert_eq!(ui_language(odd.as_bytes()), None, "{odd}");
            assert_eq!(spoken(odd), Lang::En, "{odd}");
        }
        assert_eq!(from_file(Path::new("/nonexistent/localeInfo")), None);
    }
}
