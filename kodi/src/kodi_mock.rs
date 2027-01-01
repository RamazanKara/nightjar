//! Headless fake-Kodi side runner for x86_64 verification without a TV box.
//!
//! Creates `--data-dir`, prints a single-line JSON `ready` event on stdout, accepts simple
//! line commands (`ping`, `quit`) from stdin until EOF, and emits a `shutdown` event on exit.

use std::io;

use crate::backend::Backend;
use crate::options::Options;

/// Run the headless mock handshake against stdout/stdin.
pub fn run(options: &Options, backend: Backend) -> io::Result<()> {
    std::fs::create_dir_all(&options.data_dir)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut writer = io::BufWriter::new(stdout.lock());
    run_with_io(options, backend, stdin.lock(), &mut writer)
}

fn run_with_io<R: io::BufRead, W: io::Write>(
    options: &Options,
    backend: Backend,
    reader: R,
    writer: &mut W,
) -> io::Result<()> {
    let audio = options.audio_device.as_deref().unwrap_or("default");
    let language = options.language.as_deref().unwrap_or("");
    writeln!(
        writer,
        "{{\"event\":\"ready\",\"backend\":\"{}\",\"arch\":\"{}\",\"audio_device\":\"{}\",\"language\":\"{}\",\"kodi_mock\":{},\"data_dir\":\"{}\"}}",
        json_escape(backend.as_str()),
        json_escape(std::env::consts::ARCH),
        json_escape(audio),
        json_escape(language),
        options.kodi_mock,
        json_escape(&options.data_dir.to_string_lossy()),
    )?;
    writer.flush()?;

    if options.kodi_mock {
        for line in reader.lines() {
            let line = line?;
            match line.trim() {
                "" => continue,
                "ping" => {
                    writeln!(writer, "{{\"event\":\"pong\"}}")?;
                    writer.flush()?;
                }
                "quit" => break,
                other => {
                    writeln!(
                        writer,
                        "{{\"event\":\"ignored\",\"command\":\"{}\"}}",
                        json_escape(other)
                    )?;
                    writer.flush()?;
                }
            }
        }
    }

    writeln!(writer, "{{\"event\":\"shutdown\",\"ok\":true}}")?;
    writer.flush()?;
    Ok(())
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_ready_pong_and_shutdown_events() {
        let dir = std::env::temp_dir().join(format!("nightjar-kodi-test-{}", std::process::id()));
        let options = Options {
            data_dir: dir.clone(),
            audio_device: Some("surround51:CARD=HDMI,DEV=0".to_owned()),
            language: Some("en-GB".to_owned()),
            backend: crate::options::RequestedBackend::Headless,
            desktop_bin: None,
            no_display: true,
            kodi_mock: true,
            ..Options::default()
        };
        let input = io::Cursor::new("ping\nunknown\nquit\n");
        let mut out = Vec::new();
        run_with_io(&options, Backend::Headless, input, &mut out).expect("mock run");
        let text = String::from_utf8(out).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("\"event\":\"ready\""));
        assert!(lines[0].contains("\"backend\":\"headless\""));
        assert!(lines[0].contains("\"audio_device\":\"surround51:CARD=HDMI,DEV=0\""));
        assert!(lines[0].contains("\"language\":\"en-GB\""));
        assert!(lines[0].contains("\"kodi_mock\":true"));
        assert_eq!(lines[1], "{\"event\":\"pong\"}");
        assert_eq!(lines[2], "{\"event\":\"ignored\",\"command\":\"unknown\"}");
        assert_eq!(lines[3], "{\"event\":\"shutdown\",\"ok\":true}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn escapes_quotes_and_backslashes_in_json() {
        assert_eq!(json_escape("a\"b\\c\n"), "a\\\"b\\\\c\\n");
    }
}
