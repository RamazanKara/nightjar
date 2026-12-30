//! Settings → Advanced → Latency benchmark: this device's display, input, timer and decoder timing
//! without a PC, as Android's `LatencyBenchmarkActivity`. The test itself is
//! `crate::latency_bench`; app/launcher.rs starts it, feeds it the launcher's frames and input, and stops
//! it when the page is left. Copy results uses the clipboard where this session has one, and
//! otherwise writes the text to the config directory and says where.

use std::path::PathBuf;

use super::*;
use crate::latency_bench::{Codec, Metric};

/// A result row has its label and its value, no hint.
const NO_HINT: &str = "";

/// The results text `Copy results` writes when this session has no clipboard, in the config
/// directory: the same JSON Android's Share results gives.
const RESULTS_FILE: &str = "device-results.json";

/// What Copy results did with the text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Copied {
    /// The clipboard has it: paste it anywhere.
    Clipboard,
    /// There is no clipboard here (a tty session): the text is in this file.
    File(PathBuf),
}

/// Where Copy results leaves `text`: the clipboard when this session has one (the platform says
/// so in `clipboard`), else [`RESULTS_FILE`] under the directory returned by `config_dir`, so a
/// tty session with no clipboard can still share the results. `config_dir` is only queried when
/// the clipboard did not take the text.
fn copy_results<F>(text: &str, clipboard: bool, config_dir: F) -> Result<Copied, String>
where
    F: FnOnce() -> Result<PathBuf, String>,
{
    if clipboard {
        return Ok(Copied::Clipboard);
    }
    let dir = config_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(RESULTS_FILE);
    crate::config::write_private(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(Copied::File(path))
}

impl Launcher {
    pub(super) fn latency_benchmark_page(
        &mut self,
        ui: &mut Ui,
        _view: &View<'_>,
        commands: &mut Vec<Command>,
    ) {
        let focus = std::mem::take(&mut self.focus_screen);
        let bench = &self.latency_bench;
        // Every frame of the test is a sample: the page draws each refresh until it ends.
        if bench.timing() {
            ui.ctx().request_repaint();
        }
        let mut copy = false;
        column(ui, SETTINGS_W, |ui| {
            ui.horizontal(|ui| {
                let running = bench.running();
                let button = if running {
                    primary_button(ui, "Stop test")
                } else {
                    primary_button(ui, "Start 10-second test")
                };
                if focus {
                    button.request_focus();
                }
                if button.clicked() {
                    commands.push(if running {
                        Command::StopLatencyBenchmark
                    } else {
                        Command::StartLatencyBenchmark
                    });
                }
                copy = quiet_button(ui, "Copy results").clicked();
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::L));
            let device = bench.device.clone().unwrap_or_default();
            let unknown = tr("no data yet");
            let caption = |ui: &mut Ui, line: String| {
                ui.label(
                    RichText::new(line)
                        .font(regular(text::BODY))
                        .color(ON_SURFACE_VARIANT),
                );
            };
            if let Some(hz) = device.panel_hz {
                caption(
                    ui,
                    trf("Reported panel refresh: {} Hz", &[&format!("{hz:.2}")]),
                );
            }
            let (rate, frames) = device.audio.map_or_else(
                || (unknown.to_owned(), unknown.to_owned()),
                |(rate, frames)| (rate.to_string(), frames.to_string()),
            );
            caption(
                ui,
                trf(
                    "Reported audio: {0} Hz · {1} frames per buffer",
                    &[&rate, &frames],
                ),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            for metric in Metric::ALL {
                let value = bench
                    .shown(metric)
                    .map_or_else(|| unknown.to_owned(), |summary| summary.text());
                row(ui, metric.label(), NO_HINT, |ui| {
                    ui.label(
                        RichText::new(value)
                            .font(regular(text::BODY))
                            .color(ON_SURFACE_VARIANT),
                    )
                });
            }
            section(ui, "Decoder benchmark");
            for codec in Codec::ALL {
                let value = match bench.result(codec) {
                    Some(result) => match &result.outcome {
                        Ok(measured) => {
                            let ms = trf(
                                "{} ms",
                                &[&format!("{:.2}", measured.median_us as f64 / 1000.0)],
                            );
                            format!("{ms} · {}", measured.hardware.unwrap_or(tr("Software")))
                        }
                        Err(_) => tr("Not supported").to_owned(),
                    },
                    None if bench.running() => tr("Testing…").to_owned(),
                    None => unknown.to_owned(),
                };
                row(ui, codec.name(), NO_HINT, |ui| {
                    ui.label(
                        RichText::new(value)
                            .font(regular(text::BODY))
                            .color(ON_SURFACE_VARIANT),
                    )
                });
            }
        });
        if copy {
            let text = self.latency_bench.json(crate::VERSION);
            // SDL, not egui's copy command: its answer says whether this session has a clipboard at
            // all (a tty has none), so a copy that goes nowhere leaves the text in a file instead.
            let clipboard = (crate::platform_hooks::hooks().copy_text)(&text);
            let copied = copy_results(&text, clipboard, || {
                crate::config::config_dir().map_err(|e| e.to_string())
            });
            match copied {
                Ok(Copied::Clipboard) => self.toast(tr("Results copied")),
                Ok(Copied::File(path)) => {
                    eprintln!(
                        "nightjar: no clipboard here; device results saved to {}",
                        path.display()
                    );
                    self.toast(trf("Results saved to {}", &[&path.display()]));
                }
                Err(e) => self.message(tr("Could not save the results"), e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, empty, under the temp directory.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nightjar-results-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn with_a_clipboard_the_results_are_not_written_to_a_file() {
        let dir = scratch("clipboard");
        let text = crate::latency_bench::Bench::fixture().json("test");
        let mut queried_dir = false;
        let result = copy_results(&text, true, || {
            queried_dir = true;
            Err("HOME is not set".into())
        });
        assert_eq!(result, Ok(Copied::Clipboard));
        assert!(
            !queried_dir,
            "config_dir must not be queried when clipboard copy succeeded"
        );
        assert!(
            !dir.exists(),
            "nothing is written when the clipboard took the text"
        );
    }

    #[test]
    fn without_a_clipboard_the_results_are_written_under_the_config_dir() {
        let dir = scratch("file");
        let text = crate::latency_bench::Bench::fixture().json("test");
        let Copied::File(path) = copy_results(&text, false, || Ok(dir.clone())).unwrap() else {
            panic!("a file without a clipboard");
        };
        assert_eq!(path, dir.join(RESULTS_FILE));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            text,
            "the file is the results text"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_clipboard_a_missing_config_dir_reports_the_error() {
        let text = crate::latency_bench::Bench::fixture().json("test");
        assert_eq!(
            copy_results(&text, false, || Err("HOME is not set".into())),
            Err("HOME is not set".into())
        );
    }
}
