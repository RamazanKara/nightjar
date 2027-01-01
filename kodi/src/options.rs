//! Command-line arguments passed by the Kodi add-on unit (`script.nightjar/default.py`).

use std::path::PathBuf;

/// Explicit backend override requested on the command line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestedBackend {
    #[default]
    Auto,
    CoreElec,
    LibreElec,
    Headless,
}

impl RequestedBackend {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "auto" => Ok(Self::Auto),
            "coreelec" => Ok(Self::CoreElec),
            "libreelec" => Ok(Self::LibreElec),
            "headless" => Ok(Self::Headless),
            _ => Err(format!(
                "unknown --backend value '{value}' (expected auto, coreelec, libreelec, or headless)"
            )),
        }
    }
}

/// Parsed command-line options for `nightjar-kodi`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub data_dir: PathBuf,
    pub audio_device: Option<String>,
    pub language: Option<String>,
    pub backend: RequestedBackend,
    pub desktop_bin: Option<PathBuf>,
    pub extra_lib_dir: Option<PathBuf>,
    pub host: Option<String>,
    pub app: Option<String>,
    pub quit_on_exit: bool,
    pub no_display: bool,
    pub kodi_mock: bool,
    pub probe: bool,
    pub report_path: Option<PathBuf>,
    pub sysfs_root: PathBuf,
    pub dev_root: PathBuf,
}

impl Options {
    /// Parse options from an iterator of CLI arguments (excluding argv[0]).
    pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("{arg} requires a value"))
            };
            match arg.as_str() {
                "--data-dir" => options.data_dir = PathBuf::from(value()?),
                "--audio-device" => options.audio_device = Some(value()?),
                "--language" => options.language = Some(value()?),
                "--backend" => options.backend = RequestedBackend::parse(&value()?)?,
                "--desktop-bin" => options.desktop_bin = Some(PathBuf::from(value()?)),
                "--extra-lib-dir" => options.extra_lib_dir = Some(PathBuf::from(value()?)),
                "--host" => options.host = Some(value()?),
                "--app" => options.app = Some(value()?),
                "--quit-on-exit" => options.quit_on_exit = true,
                "--no-display" => options.no_display = true,
                "--kodi-mock" => options.kodi_mock = true,
                "--probe" => options.probe = true,
                "--report" => options.report_path = Some(PathBuf::from(value()?)),
                "--sysfs-root" => options.sysfs_root = PathBuf::from(value()?),
                "--dev-root" => options.dev_root = PathBuf::from(value()?),
                _ => return Err(format!("unknown argument '{arg}'")),
            }
        }
        if options.data_dir.as_os_str().is_empty() {
            return Err("--data-dir is required".to_owned());
        }
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Options, String> {
        Options::parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn parses_full_addon_command_line() {
        let opts = parse(
            "--data-dir /tmp/nj --audio-device surround71:CARD=A,DEV=0 --language de-DE \
             --backend coreelec --no-display --kodi-mock",
        )
        .expect("valid args");
        assert_eq!(opts.data_dir, PathBuf::from("/tmp/nj"));
        assert_eq!(opts.audio_device.as_deref(), Some("surround71:CARD=A,DEV=0"));
        assert_eq!(opts.language.as_deref(), Some("de-DE"));
        assert_eq!(opts.backend, RequestedBackend::CoreElec);
        assert!(opts.no_display);
        assert!(opts.kodi_mock);
    }

    #[test]
    fn rejects_missing_data_dir_or_unknown_args() {
        assert!(parse("").is_err());
        assert!(parse("--data-dir").is_err());
        assert!(parse("--data-dir /d --bogus").is_err());
        assert!(parse("--data-dir /d --backend tv").is_err());
    }
}
