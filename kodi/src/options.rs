//! Command-line arguments passed by `script.nightjar/default.py`.

use std::path::PathBuf;

/// Default HTTP port for Rubylight / Moonlight hosts.
pub const DEFAULT_HTTP_PORT: u16 = 47989;
/// Default private-LAN mDNS discovery window in milliseconds.
pub const DEFAULT_DISCOVER_MS: u64 = 1500;

/// Explicit backend override requested on the command line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestedBackend {
    #[default]
    Auto,
    CoreElec,
    LibreElec,
}

impl RequestedBackend {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "auto" => Ok(Self::Auto),
            "coreelec" => Ok(Self::CoreElec),
            "libreelec" => Ok(Self::LibreElec),
            _ => Err(format!(
                "unknown --backend value '{value}' (expected auto, coreelec, or libreelec)"
            )),
        }
    }
}

/// Top-level command mode for `nightjar-kodi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Pair with a Rubylight PC using `nightjar-core` and save into `config_dir`.
    Pair { address: String, http_port: u16 },
    /// Discover private-LAN Rubylight PCs via mDNS (`_nvstream._tcp.local.`).
    Discover { timeout_ms: u64 },
    /// Collect a read-only sanitized hardware/software capability report.
    Probe,
    /// Launch `nightjar-desktop --kms` on LibreELEC (or report unsupported on CoreELEC).
    Launch,
}

/// Parsed command-line options for `nightjar-kodi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    pub data_dir: PathBuf,
    pub config_dir: Option<PathBuf>,
    pub audio_device: Option<String>,
    pub language: Option<String>,
    pub backend: RequestedBackend,
    pub desktop_bin: Option<PathBuf>,
    pub extra_lib_dir: Option<PathBuf>,
    pub host: Option<String>,
    pub app: Option<String>,
    pub quit_on_exit: bool,
    pub report_path: Option<PathBuf>,
    pub sysfs_root: PathBuf,
    pub dev_root: PathBuf,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Launch,
            data_dir: PathBuf::new(),
            config_dir: None,
            audio_device: None,
            language: None,
            backend: RequestedBackend::Auto,
            desktop_bin: None,
            extra_lib_dir: None,
            host: None,
            app: None,
            quit_on_exit: false,
            report_path: None,
            sysfs_root: PathBuf::new(),
            dev_root: PathBuf::new(),
        }
    }
}

impl Options {
    /// Shared Nightjar settings folder (`NIGHTJAR_CONFIG_DIR`) used by both `nightjar-kodi`
    /// and `nightjar-desktop`.
    pub fn resolved_config_dir(&self) -> PathBuf {
        self.config_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("config"))
    }

    /// Parse options from an iterator of CLI arguments (excluding argv[0]).
    pub fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = args.peekable();
        let mut options = Self::default();
        let mut pair_mode = false;
        let mut discover_mode = false;
        let mut pair_address: Option<String> = None;
        let mut pair_port: u16 = DEFAULT_HTTP_PORT;
        let mut timeout_ms: u64 = DEFAULT_DISCOVER_MS;
        let mut probe_mode = false;

        match args.peek().map(String::as_str) {
            Some("pair") => {
                args.next();
                pair_mode = true;
            }
            Some("discover") => {
                args.next();
                discover_mode = true;
            }
            _ => {}
        }

        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} requires a value"));
            match arg.as_str() {
                "--data-dir" => options.data_dir = PathBuf::from(value()?),
                "--config-dir" => options.config_dir = Some(PathBuf::from(value()?)),
                "--audio-device" => options.audio_device = Some(value()?),
                "--language" => options.language = Some(value()?),
                "--backend" => options.backend = RequestedBackend::parse(&value()?)?,
                "--desktop-bin" => options.desktop_bin = Some(PathBuf::from(value()?)),
                "--extra-lib-dir" => options.extra_lib_dir = Some(PathBuf::from(value()?)),
                "--host" => options.host = Some(non_flag("--host", value()?)?),
                "--app" => options.app = Some(non_flag("--app", value()?)?),
                "--quit-on-exit" => options.quit_on_exit = true,
                "--probe" => probe_mode = true,
                "--report" => options.report_path = Some(PathBuf::from(value()?)),
                "--sysfs-root" => options.sysfs_root = PathBuf::from(value()?),
                "--dev-root" => options.dev_root = PathBuf::from(value()?),
                "--address" if pair_mode => pair_address = Some(non_flag("--address", value()?)?),
                "--port" if pair_mode => {
                    let raw = value()?;
                    pair_port = raw
                        .parse::<u16>()
                        .ok()
                        .filter(|&p| p > 0)
                        .ok_or_else(|| format!("invalid --port '{raw}'"))?;
                }
                "--timeout-ms" if discover_mode => {
                    let raw = value()?;
                    timeout_ms = raw
                        .parse::<u64>()
                        .ok()
                        .filter(|&ms| (100..=15_000).contains(&ms))
                        .ok_or_else(|| format!("invalid --timeout-ms '{raw}'"))?;
                }
                _ => return Err(format!("unknown argument '{arg}'")),
            }
        }

        if !discover_mode && options.data_dir.as_os_str().is_empty() {
            return Err("--data-dir is required".to_owned());
        }

        options.mode = if pair_mode {
            let address = pair_address.ok_or_else(|| "pair requires --address <ip>".to_owned())?;
            Mode::Pair {
                address,
                http_port: pair_port,
            }
        } else if discover_mode {
            Mode::Discover { timeout_ms }
        } else if probe_mode {
            Mode::Probe
        } else {
            Mode::Launch
        };

        Ok(options)
    }
}

fn non_flag(flag: &str, value: String) -> Result<String, String> {
    if value.is_empty() || value.starts_with('-') {
        return Err(format!("invalid value for {flag}"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Options, String> {
        Options::parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn parses_launch_pair_and_discover_command_lines() {
        let opts = parse(
            "--data-dir /tmp/nj --audio-device surround71:CARD=A,DEV=0 --language de-DE \
             --backend libreelec --host HOST-1 --app GAME-7 --quit-on-exit",
        )
        .expect("valid launch args");
        assert_eq!(opts.mode, Mode::Launch);
        assert_eq!(opts.resolved_config_dir(), PathBuf::from("/tmp/nj/config"));

        let pair = parse("pair --data-dir /tmp/nj --address 192.168.1.50 --port 48010")
            .expect("valid pair args");
        assert_eq!(
            pair.mode,
            Mode::Pair {
                address: "192.168.1.50".to_owned(),
                http_port: 48010,
            }
        );

        let disc = parse("discover --timeout-ms 800").expect("valid discover args");
        assert_eq!(disc.mode, Mode::Discover { timeout_ms: 800 });
    }

    #[test]
    fn rejects_invalid_or_flag_like_values() {
        assert!(parse("").is_err());
        assert!(parse("--data-dir /d --host --evil").is_err());
        assert!(parse("pair --data-dir /d --address -bad").is_err());
        assert!(parse("pair --data-dir /d --address 192.168.1.5 --port 0").is_err());
        assert!(parse("discover --timeout-ms 0").is_err());
        assert!(parse("--data-dir /d --bogus").is_err());
    }
}
