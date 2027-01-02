//! Nightjar for Kodi (LibreELEC companion binary, protocol pairing/discovery helper, and probe).

use std::process::ExitCode;
use std::time::Duration;

use nightjar_kodi::backend::{self, Backend, Probes};
use nightjar_kodi::libreelec;
use nightjar_kodi::options::{Mode, Options};
use nightjar_kodi::pair;
use nightjar_kodi::probe;

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(err) => {
            eprintln!("nightjar-kodi: {err}");
            return ExitCode::from(2);
        }
    };

    match &options.mode {
        Mode::Pair { address, http_port } => {
            let mut stdout = std::io::stdout().lock();
            match pair::run_pair(
                &options.resolved_config_dir(),
                address,
                *http_port,
                &mut stdout,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("nightjar-kodi: pair failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::Discover { timeout_ms } => {
            let mut stdout = std::io::stdout().lock();
            match pair::run_discover(Duration::from_millis(*timeout_ms), &mut stdout) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("nightjar-kodi: discover failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::Probe => {
            let report_path = options
                .report_path
                .clone()
                .unwrap_or_else(|| options.data_dir.join(probe::DEFAULT_REPORT_FILE));
            match probe::run_and_write(
                &options.sysfs_root,
                &options.dev_root,
                options.desktop_bin.as_deref(),
                options.extra_lib_dir.as_deref(),
                &report_path,
            ) {
                Ok(summary) => {
                    print!("{summary}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("nightjar-kodi: probe failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::Launch => {
            let backend = backend::select(options.backend, &Probes::from_filesystem());
            match backend {
                Backend::CoreElec => {
                    eprintln!(
                        "nightjar-kodi: CoreELEC (Amlogic) streaming is not supported yet; \
                         run --probe to check this box"
                    );
                    ExitCode::from(3)
                }
                Backend::Unsupported => {
                    eprintln!(
                        "nightjar-kodi: LibreELEC or a Kodi systemd appliance is required \
                         for display handoff"
                    );
                    ExitCode::from(3)
                }
                Backend::LibreElec => {
                    let Some(desktop_bin) = &options.desktop_bin else {
                        eprintln!("nightjar-kodi: --desktop-bin is required on LibreELEC");
                        return ExitCode::from(2);
                    };
                    match libreelec::build_command(desktop_bin, &options).status() {
                        Ok(status) if status.success() => ExitCode::SUCCESS,
                        Ok(status) => {
                            eprintln!("nightjar-kodi: nightjar-desktop exited with {status}");
                            ExitCode::FAILURE
                        }
                        Err(err) => {
                            eprintln!("nightjar-kodi: failed to start nightjar-desktop: {err}");
                            ExitCode::FAILURE
                        }
                    }
                }
            }
        }
    }
}
