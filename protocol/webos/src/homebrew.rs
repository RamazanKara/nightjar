//! The one way Nightjar Root does something as root: Homebrew Channel's service, which runs as root
//! on a rooted TV and runs a shell command for an app that asks. `root_tune` and `game_mode` write
//! the commands; nothing a player, a PC or the network says gets into one unless [`word`] took it.
//!
//! The service has no time limit. A command nobody waits for any more still runs, so a write
//! without an answer may have happened, or may still happen.

use std::time::Duration;

use serde_json::{Value, json};

const CONFIGURATION: &str = "luna://org.webosbrew.hbchannel.service/getConfiguration";
const EXEC: &str = "luna://org.webosbrew.hbchannel.service/exec";
/// The longest a single question may take. All of them are asked off the app's main thread.
pub const ANSWER_WAIT: Duration = Duration::from_secs(3);
const LONGEST_WORD: usize = 64;

/// The TV's services, as an app without the system's rights reaches them.
pub trait Tv {
    /// The answer of the service at `uri`, or `None` when none came within `wait`.
    fn ask(&self, uri: &str, request: &str, wait: Duration) -> Option<Vec<u8>>;
}

pub struct Webos;

impl Tv for Webos {
    fn ask(&self, uri: &str, request: &str, wait: Duration) -> Option<Vec<u8>> {
        crate::locale::ask_webos_timeout(uri, request, wait)
    }
}

/// Whether Homebrew Channel is there and runs as root; `None` when nothing answered. A TV without
/// it answers at once that there is no such service.
pub fn has_root(tv: &dyn Tv) -> Option<bool> {
    let answer: Value = serde_json::from_slice(&tv.ask(CONFIGURATION, "{}", ANSWER_WAIT)?).ok()?;
    let yes = |key: &str| answer.get(key).and_then(Value::as_bool) == Some(true);
    Some(yes("returnValue") && yes("root"))
}

/// Runs `command` as root and returns what it printed. `None` says nothing about whether it ran.
/// The service calls a command that ends with an error a failure, so each ends with `true` here and
/// is judged by what it printed or changed.
pub fn run(tv: &dyn Tv, command: &str) -> Option<String> {
    let request = json!({ "command": format!("{command}; true") }).to_string();
    let answer: Value = serde_json::from_slice(&tv.ask(EXEC, &request, ANSWER_WAIT)?).ok()?;
    if answer.get("returnValue").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(answer.get("stdoutString")?.as_str()?.to_owned())
}

/// `value`, if it is a plain name such as `hdrFilmMaker`: nothing a shell or JSON would read as
/// more than that.
pub fn word(value: &str) -> Option<&str> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    ((1..=LONGEST_WORD).contains(&value.len()) && value.bytes().all(plain)).then_some(value)
}

/// One `luna-send` as root. `payload` holds plain words only; one with a quote or a line break
/// would leave the quotes here and is refused.
pub fn luna_send(uri: &'static str, payload: &Value) -> Option<String> {
    let payload = payload.to_string();
    let stays_inside = !payload.contains('\'') && !payload.chars().any(char::is_control);
    stays_inside.then(|| format!("luna-send -n 1 {uri} '{payload}'"))
}

/// Runs `commands` one after the other in one go and returns the JSON each printed. Marks around
/// each keep a missing answer from passing the next one's off as its own.
pub fn run_each(tv: &dyn Tv, commands: &[String]) -> Vec<Option<Value>> {
    let mark = |at: usize, end: &str| format!("__NJ_{at}_{end}__");
    let script: Vec<String> = commands
        .iter()
        .enumerate()
        .map(|(at, command)| {
            let (begin, end) = (mark(at, "BEGIN"), mark(at, "END"));
            format!("echo {begin}; {command}; echo; echo {end}")
        })
        .collect();
    let printed = run(tv, &script.join("; ")).unwrap_or_default();
    (0..commands.len())
        .map(|at| {
            let (_, rest) = printed.split_once(&mark(at, "BEGIN"))?;
            let (answer, _) = rest.split_once(&mark(at, "END"))?;
            serde_json::from_str(answer.trim()).ok()
        })
        .collect()
}

/// A TV whose Homebrew Channel runs each command in a real shell, with the programs of `path`.
#[cfg(test)]
pub struct ShellTv {
    pub path: std::path::PathBuf,
}

#[cfg(test)]
impl Tv for ShellTv {
    fn ask(&self, uri: &str, request: &str, _wait: Duration) -> Option<Vec<u8>> {
        assert_eq!(uri, EXEC);
        let request: Value = serde_json::from_str(request).expect("a JSON request");
        let done = std::process::Command::new("sh")
            .args(["-c", request["command"].as_str().expect("a command")])
            .env("PATH", format!("{}:/usr/bin:/bin", self.path.display()))
            .output()
            .expect("sh runs");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert_eq!(text(&done.stderr), "", "the shell complained");
        // As the service does: a command that ended with an error counts as failed.
        let answer = json!({
            "returnValue": done.status.success(),
            "stdoutString": text(&done.stdout),
        });
        Some(answer.to_string().into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Answers(Option<&'static str>);

    impl Tv for Answers {
        fn ask(&self, _uri: &str, _request: &str, _wait: Duration) -> Option<Vec<u8>> {
            self.0.map(|text| text.as_bytes().to_vec())
        }
    }

    #[test]
    fn only_a_service_that_runs_as_root_counts_as_root() {
        let root = |answer| has_root(&Answers(answer));
        assert_eq!(
            root(Some(r#"{"returnValue":true,"root":true}"#)),
            Some(true)
        );
        assert_eq!(
            root(Some(r#"{"returnValue":true,"root":false}"#)),
            Some(false)
        );
        assert_eq!(root(Some(r#"{"returnValue":true}"#)), Some(false));
        let missing = r#"{"returnValue":false,"errorCode":-1,"errorText":"Service does not exist: org.webosbrew.hbchannel.service."}"#;
        assert_eq!(root(Some(missing)), Some(false));
        // Nothing or half an answer says nothing either way.
        assert_eq!(root(None), None);
        assert_eq!(root(Some("")), None);
    }

    #[test]
    fn a_word_never_says_more_to_a_shell_or_to_json() {
        for plain in ["hdrFilmMaker", "game", "low", "aiSound_2"] {
            assert_eq!(word(plain), Some(plain));
        }
        let long = "a".repeat(LONGEST_WORD + 1);
        for refused in [
            "", "a b", "a'b", "a;b", "$(id)", "a\"b", "a\nb", "ä", "../x", &long,
        ] {
            assert_eq!(word(refused), None, "{refused:?}");
        }
        let uri = "luna://com.webos.settingsservice/setSystemSettings";
        assert!(luna_send(uri, &json!({ "a": "it's" })).is_none());
        assert_eq!(
            luna_send(uri, &json!({ "a": "b" })).as_deref(),
            Some(
                r#"luna-send -n 1 luna://com.webos.settingsservice/setSystemSettings '{"a":"b"}'"#
            )
        );
    }

    #[test]
    fn a_command_without_an_answer_leaves_the_others_theirs() {
        let tv = ShellTv {
            path: "/nonexistent".into(),
        };
        let commands = [
            r#"echo '{"a":1}'"#.to_owned(),
            // Prints nothing and ends with an error.
            "false".to_owned(),
            r#"printf '{\n "b": 2\n}'"#.to_owned(),
        ];
        assert_eq!(
            run_each(&tv, &commands),
            [Some(json!({ "a": 1 })), None, Some(json!({ "b": 2 }))]
        );
    }

    #[test]
    fn a_failed_last_step_does_not_hide_what_a_command_printed() {
        let tv = ShellTv {
            path: "/nonexistent".into(),
        };
        assert_eq!(run(&tv, "echo done; false").as_deref(), Some("done\n"));
    }
}
