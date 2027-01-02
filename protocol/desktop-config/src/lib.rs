//! Nightjar desktop configuration, localized UI strings, keyboard/gamepad bindings,
//! PIN lock policy and pure state/math types shared across the desktop crates without
//! pulling `egui`, `sdl3-sys`, `windows`, `ring` or native media SDKs.

pub const VERSION: &str = env!("NIGHTJAR_VERSION");

pub mod app_types;
pub mod assist;
pub mod clips;
pub mod config;
pub mod controller_layers;
pub mod dualsense_reports;
pub mod failure_text;
pub mod gamepad_types;
pub mod host_error;
pub mod hosts_types;
pub mod latency_bench_state;
pub mod menu_button_place;
pub mod network_types;
pub mod pads_view;
pub mod performance;
pub mod pin_lock;
pub mod plugin_text;
pub mod power_types;
pub mod shortcuts;
pub mod stream_types;
pub mod strings;
pub mod tips;
pub mod version_name;
pub mod window_place_types;
pub mod wol_types;

use std::path::{Path, PathBuf};

/// The platform Downloads folder (or `$HOME/Documents` on iOS, exposed via the Files app; tvOS has
/// no Documents, only `Library/Caches`).
pub fn downloads_dir() -> Option<PathBuf> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let dir = if cfg!(target_os = "tvos") {
            "Library/Caches"
        } else {
            "Documents"
        };
        return std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| PathBuf::from(home).join(dir));
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
        .or_else(platform_downloads_fallback)
}

/// Where a saved file is, in words the player can follow: its path, or on iPhone and iPad its place
/// in the Files app, which shows the app's folder as "Nightjar".
pub fn shown_path(path: &Path) -> String {
    let app_folder = if cfg!(target_os = "ios") {
        downloads_dir()
    } else {
        None
    };
    shown_path_in(path, app_folder.as_deref())
}

/// Deletes `path` when it is a copy iOS's file picker made of a chosen file, once nothing needs it:
/// iOS leaves the copies in the app's temporary folder, where a sent video takes its size a second
/// time. Any other file stays.
pub fn discard_picked_copy(path: &Path) {
    if cfg!(target_os = "ios") {
        discard_copy_in(&std::env::temp_dir(), path);
    }
}

/// The picker's copies are in folders ending in `-Inbox` in the temporary folder `temp`, each in a
/// folder of its own there. Whether `path` was one.
pub fn discard_copy_in(temp: &Path, path: &Path) -> bool {
    // The picker and the environment may name the same folder with and without /private.
    let (Ok(temp), Ok(path)) = (temp.canonicalize(), path.canonicalize()) else {
        return false;
    };
    let copy = path.strip_prefix(&temp).is_ok_and(|inside| {
        let mut parts = inside.components();
        let inbox = parts
            .next()
            .map(|c| c.as_os_str().to_string_lossy().ends_with("-Inbox"));
        inbox == Some(true) && parts.next().is_some()
    });
    if !copy || !path.is_file() || std::fs::remove_file(&path).is_err() {
        return false;
    }
    // Its own folder; one that holds more files stays.
    if let Some(folder) = path.parent().filter(|f| f.parent() != Some(temp.as_path())) {
        let _ = std::fs::remove_dir(folder);
    }
    true
}

fn shown_path_in(path: &Path, app_folder: Option<&Path>) -> String {
    match app_folder.and_then(|folder| path.strip_prefix(folder).ok()) {
        Some(inside) => Path::new("Nightjar").join(inside).display().to_string(),
        None => path.display().to_string(),
    }
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn platform_downloads_fallback() -> Option<PathBuf> {
    // Linux and macOS share the XDG_DOWNLOAD_DIR and $HOME/Downloads fallback.
    #[cfg(unix)]
    {
        unix_downloads_fallback(
            std::env::var_os("XDG_DOWNLOAD_DIR").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )
    }
    // Windows relies on SHGetKnownFolderPath via directories::UserDirs rather than Unix env vars.
    #[cfg(not(unix))]
    {
        None
    }
}

// Compiled on Unix (Linux and macOS) runtime targets and in cross-platform unit tests.
#[cfg(any(all(unix, not(any(target_os = "ios", target_os = "tvos"))), test))]
fn unix_downloads_fallback(
    xdg_download: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = xdg_download.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    home.filter(|v| !v.is_empty())
        .map(|dir| PathBuf::from(dir).join("Downloads"))
}

static INTERNET_HOOK: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();

/// Registers the tunnel toggle invoked whenever settings are loaded or saved.
pub fn register_internet_hook(hook: fn(bool)) {
    let _ = INTERNET_HOOK.set(hook);
}

pub(crate) fn notify_internet_enabled(on: bool) {
    if let Some(hook) = INTERNET_HOOK.get() {
        hook(on);
    }
}

impl From<config::HostDisplay> for nightjar_policy::http::HostDisplay {
    fn from(value: config::HostDisplay) -> Self {
        match value {
            config::HostDisplay::HostDefault => Self::HostDefault,
            config::HostDisplay::Exclusive => Self::Exclusive,
            config::HostDisplay::ExtendedPrimary => Self::ExtendedPrimary,
            config::HostDisplay::Extended => Self::Extended,
            config::HostDisplay::ExtendedIsolated => Self::ExtendedIsolated,
            config::HostDisplay::ExtendedPrimaryIsolated => Self::ExtendedPrimaryIsolated,
            config::HostDisplay::Physical => Self::Physical,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use super::{discard_copy_in, shown_path_in, unix_downloads_fallback};

    #[test]
    fn a_file_in_the_apps_folder_is_shown_as_the_files_app_shows_it() {
        let folder = Path::new("/var/mobile/Containers/Data/Application/0A1B/Documents");
        assert_eq!(
            PathBuf::from(shown_path_in(&folder.join("report.txt"), Some(folder))),
            Path::new("Nightjar").join("report.txt")
        );
        let elsewhere = Path::new("/home/u/Downloads/report.txt");
        for app_folder in [Some(folder), None] {
            assert_eq!(
                shown_path_in(elsewhere, app_folder),
                "/home/u/Downloads/report.txt"
            );
        }
    }

    #[test]
    fn only_a_picked_copy_is_deleted() {
        let temp = std::env::temp_dir().join(format!("nightjar-copies-{}", std::process::id()));
        let inbox = temp.join("app-Inbox");
        let own = inbox.join("1");
        std::fs::create_dir_all(&own).unwrap();
        let elsewhere = temp.join("Documents");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let file = |folder: &Path, name: &str| {
            let path = folder.join(name);
            std::fs::write(&path, b"data").unwrap();
            path
        };
        for kept in [file(&temp, "a.mp4"), file(&elsewhere, "a.mp4")] {
            assert!(!discard_copy_in(&temp, &kept));
            assert!(kept.is_file());
        }
        // A file of the player's in a folder that only sounds like it, outside the app's.
        assert!(!discard_copy_in(&elsewhere, &file(&own, "a.mp4")));
        assert!(discard_copy_in(&temp, &own.join("a.mp4")));
        assert!(!own.exists(), "its folder goes with it");
        assert!(discard_copy_in(&temp, &file(&inbox, "b.mp4")));
        assert!(inbox.is_dir());
        assert!(!discard_copy_in(&temp, &inbox));
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn unix_downloads_fallback_uses_xdg_or_home_downloads() {
        assert_eq!(
            unix_downloads_fallback(Some(OsStr::new("/tmp/dl")), Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/tmp/dl"))
        );
        assert_eq!(
            unix_downloads_fallback(Some(OsStr::new("")), Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/home/u").join("Downloads"))
        );
        assert_eq!(
            unix_downloads_fallback(None, Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/home/u").join("Downloads"))
        );
        assert_eq!(unix_downloads_fallback(None, Some(OsStr::new(""))), None);
        assert_eq!(unix_downloads_fallback(None, None), None);
    }
}
