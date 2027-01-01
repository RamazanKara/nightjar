//! Nightjar for Kodi, CoreELEC and LibreELEC boxes.
//!
//! Standalone companion binary started by `script.nightjar` after Kodi releases the display.
//! Slice 1 provides CLI parsing, backend detection, and a headless mock runner that lets the
//! add-on zip be built and exercised end-to-end on x86_64 without a TV box.

use std::process::ExitCode;

use nightjar_kodi::backend::{self, Backend, Probes};
use nightjar_kodi::kodi_mock;
use nightjar_kodi::options::Options;
use nightjar_kodi::probe;

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(err) => {
            eprintln!("nightjar-kodi: {err}");
            return ExitCode::from(2);
        }
    };

    if options.probe {
        let report_path = options
            .report_path
            .clone()
            .unwrap_or_else(|| options.data_dir.join(probe::DEFAULT_REPORT_FILE));
        return match probe::run_and_write(&options.sysfs_root, &options.dev_root, &report_path) {
            Ok(summary) => {
                print!("{summary}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("nightjar-kodi: probe failed: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let backend = backend::select(
        options.backend,
        options.no_display,
        Probes::from_filesystem(),
    );

    if options.kodi_mock || options.no_display {
        return match kodi_mock::run(&options, backend) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("nightjar-kodi: {err}");
                ExitCode::FAILURE
            }
        };
    }

    match backend {
        Backend::Headless => {
            if let Err(err) = kodi_mock::run(&options, backend) {
                eprintln!("nightjar-kodi: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Backend::CoreElec => {
            eprintln!(
                "nightjar-kodi: CoreELEC Amlogic video backend is planned for Slice 2+; \
                 pass --no-display --kodi-mock for headless verification"
            );
            ExitCode::from(3)
        }
        Backend::LibreElec => {
            if let Some(desktop_bin) = &options.desktop_bin {
                if let Err(err) = run_libreelec_desktop(desktop_bin, &options) {
                    eprintln!("nightjar-kodi: {err}");
                    return ExitCode::FAILURE;
                }
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "nightjar-kodi: LibreELEC backend delegates to nightjar-desktop --kms; \
                     pass --desktop-bin <path> or --no-display --kodi-mock"
                );
                ExitCode::from(3)
            }
        }
    }
}

fn run_libreelec_desktop(desktop_bin: &std::path::Path, options: &Options) -> std::io::Result<()> {
    let status = std::process::Command::new(desktop_bin)
        .arg("--kms")
        .args(
            options
                .language
                .as_ref()
                .map(|lang| format!("--language={lang}")),
        )
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "nightjar-desktop exited with {status}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_headless_selects_headless_backend() {
        let backend = backend::select(
            nightjar_kodi::options::RequestedBackend::Headless,
            false,
            Probes {
                has_amvideo: true,
                has_drm_card: true,
            },
        );
        assert_eq!(backend, Backend::Headless);
    }
}
