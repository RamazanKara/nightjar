//! LibreELEC launcher helper: invokes the verified `nightjar-desktop` binary with `--kms`,
//! one shared `NIGHTJAR_CONFIG_DIR`, clean ALSA audio handoff, and companion library paths.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use crate::options::Options;

/// Map Kodi's ALSA device string (`surround71:CARD=...`, `surround51:...`, etc.) to the
/// `--audio-config` argument accepted by `nightjar-desktop`.
pub fn audio_config_for_sink(audio_device: Option<&str>) -> &'static str {
    let sink = audio_device.unwrap_or_default().to_ascii_lowercase();
    if sink.contains("surround71") {
        "7.1-surround"
    } else if sink.contains("surround51") {
        "5.1-surround"
    } else {
        "stereo"
    }
}

/// Build the `Command` that launches `nightjar-desktop --kms` with `NIGHTJAR_CONFIG_DIR`,
/// ALSA sink, and companion library paths configured.
pub fn build_command(desktop_bin: &Path, options: &Options) -> Command {
    let mut cmd = Command::new(desktop_bin);
    cmd.arg("--kms");
    if let Some(host) = options.host.as_deref() {
        cmd.arg("--host").arg(host);
    }
    if let Some(app) = options.app.as_deref() {
        cmd.arg("--app").arg(app);
    }
    if options.quit_on_exit {
        cmd.arg("--quit-on-exit");
    }
    if let Some(sink) = options.audio_device.as_deref() {
        cmd.arg("--audio-config")
            .arg(audio_config_for_sink(Some(sink)));
        cmd.env("SDL_AUDIO_DRIVER", "alsa");
        if sink != "default" && !sink.is_empty() {
            cmd.env("SDL_AUDIO_ALSA_DEFAULT_PLAYBACK_DEVICE", sink);
        }
    }

    // One shared settings folder across default.py, nightjar-kodi pair, nightjar json, and --kms.
    let config_dir = options.resolved_config_dir();
    cmd.env("NIGHTJAR_CONFIG_DIR", &config_dir);

    let mut lib_paths: Vec<OsString> = Vec::new();
    if let Some(extra) = options.extra_lib_dir.as_deref()
        && extra.is_dir()
    {
        lib_paths.push(extra.as_os_str().to_owned());
    }
    if let Some(parent) = desktop_bin.parent() {
        let bundled = parent.join("lib");
        if bundled.is_dir() {
            lib_paths.push(bundled.into_os_string());
        }
    }
    if !lib_paths.is_empty() {
        let mut joined = OsString::new();
        for (idx, part) in lib_paths.iter().enumerate() {
            if idx > 0 {
                joined.push(":");
            }
            joined.push(part);
        }
        if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH")
            && !existing.is_empty()
        {
            joined.push(":");
            joined.push(existing);
        }
        cmd.env("LD_LIBRARY_PATH", joined);
    }

    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn maps_kodi_alsa_sinks_to_desktop_audio_config() {
        assert_eq!(
            audio_config_for_sink(Some("surround71:CARD=HDMI,DEV=0")),
            "7.1-surround"
        );
        assert_eq!(
            audio_config_for_sink(Some("surround51:CARD=PCH,DEV=0")),
            "5.1-surround"
        );
        assert_eq!(audio_config_for_sink(Some("default")), "stereo");
        assert_eq!(audio_config_for_sink(None), "stereo");
    }

    #[test]
    fn builds_kms_command_with_shared_config_dir_and_extra_lib_dir() {
        let dir = std::env::temp_dir().join(format!("nightjar-le-cmd-{}", std::process::id()));
        let extra = dir.join("addon-lib");
        let bundled = dir.join("desktop/lib");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::create_dir_all(&bundled).unwrap();
        let bin = dir.join("desktop/nightjar");

        let opts = Options {
            data_dir: dir.join("data"),
            audio_device: Some("surround51:CARD=HDMI,DEV=0".to_owned()),
            extra_lib_dir: Some(extra.clone()),
            host: Some("PC-1".to_owned()),
            app: Some("APP-9".to_owned()),
            quit_on_exit: true,
            ..Options::default()
        };
        let cmd = build_command(&bin, &opts);
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--kms",
                "--host",
                "PC-1",
                "--app",
                "APP-9",
                "--quit-on-exit",
                "--audio-config",
                "5.1-surround"
            ]
        );

        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|x| x.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            envs.get("NIGHTJAR_CONFIG_DIR"),
            Some(&Some(
                dir.join("data/config").to_string_lossy().into_owned()
            ))
        );
        assert_eq!(envs.get("SDL_AUDIO_DRIVER"), Some(&Some("alsa".to_owned())));
        assert_eq!(
            envs.get("SDL_AUDIO_ALSA_DEFAULT_PLAYBACK_DEVICE"),
            Some(&Some("surround51:CARD=HDMI,DEV=0".to_owned()))
        );
        let ld = envs
            .get("LD_LIBRARY_PATH")
            .and_then(|v| v.as_deref())
            .expect("LD_LIBRARY_PATH set");
        assert!(ld.contains(&extra.to_string_lossy().to_string()));
        assert!(ld.contains(&bundled.to_string_lossy().to_string()));
        assert_eq!(cmd.get_program(), PathBuf::from(&bin).as_os_str());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
