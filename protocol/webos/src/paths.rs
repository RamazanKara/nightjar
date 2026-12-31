//! Where the app is installed and where it keeps its data on the TV.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Nightjar's data folder. Developer Mode's own scratch space: writable, kept across restarts and
/// reinstalls, and reachable from webOS Dev Manager's file browser.
pub const ORDINARY_DATA: &str = "/media/developer/temp/nightjar";

/// This app's own. Nightjar and Nightjar Root can both be installed, and neither writes to the
/// other's.
#[cfg(not(feature = "root"))]
const DATA: &str = ORDINARY_DATA;
#[cfg(feature = "root")]
const DATA: &str = "/media/developer/temp/nightjar-root";

/// The app's install folder (`appinfo.json` beside the binary).
pub fn app_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    })
    .clone()
}

fn try_writable(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // The identity's private key lives here: only this app's user may read it.
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    let probe = dir.join(".write-test");
    let written = fs::write(&probe, b"ok");
    // A write that ran out of space leaves an empty file behind.
    let _ = fs::remove_file(&probe);
    keeps_data(dir, written)
}

/// Whether `dir` stays the data folder after its write test. A full or read-only disk still holds
/// the identity and the paired PCs; the next folder would start without them, and every PC would
/// have to be paired again.
fn keeps_data(dir: &Path, written: io::Result<()>) -> Result<(), String> {
    match written {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOSPC | libc::EDQUOT | libc::EROFS)
            ) && fs::read(dir.join("identity.json")).is_ok_and(|saved| !saved.is_empty()) =>
        {
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    }
}

struct DataDir {
    path: PathBuf,
    /// The folders tried before it and why each was refused.
    refused: Vec<String>,
}

fn chosen() -> &'static DataDir {
    static DIR: OnceLock<DataDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(dir) = std::env::var_os("NIGHTJAR_DATA_DIR") {
            candidates.push(PathBuf::from(dir));
        }
        candidates.push(PathBuf::from(DATA));
        if let Some(home) = std::env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join("conf"));
        }
        if let Some(app) = app_dir() {
            candidates.push(app.join("conf"));
        }
        // The last resort is lost when the TV restarts.
        let name = Path::new(DATA).file_name().unwrap_or_default();
        candidates.push(std::env::temp_dir().join(name));
        let mut refused = Vec::new();
        for dir in candidates {
            match try_writable(&dir) {
                Ok(()) => return DataDir { path: dir, refused },
                Err(e) => refused.push(format!("{}: {e}", dir.display())),
            }
        }
        DataDir {
            path: Path::new("/tmp").join(name),
            refused,
        }
    })
}

/// A folder that keeps the identity, the paired PCs, the settings and the log between launches:
/// the first of the candidates above that this app may write to.
pub fn data_dir() -> PathBuf {
    chosen().path.clone()
}

/// Whether the data folder outlives a restart of the TV.
pub fn data_dir_persistent() -> bool {
    let path = &chosen().path;
    !(path.starts_with("/tmp") || path.starts_with(std::env::temp_dir()))
}

/// The folders refused before the data folder, for the log.
pub fn data_dir_refused() -> &'static [String] {
    &chosen().refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_keeps_the_folder_that_holds_the_pairings() {
        let dir =
            std::env::temp_dir().join(format!("nightjar-webos-full-disk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create dir");
        let failed = |code| Err(io::Error::from_raw_os_error(code));

        // Nothing saved here yet: another folder may have room.
        assert!(keeps_data(&dir, failed(libc::ENOSPC)).is_err());

        fs::write(dir.join("identity.json"), b"{}").expect("write identity");
        for code in [libc::ENOSPC, libc::EDQUOT, libc::EROFS] {
            assert!(keeps_data(&dir, failed(code)).is_ok(), "error {code}");
        }
        // A folder of another user stays refused.
        assert!(keeps_data(&dir, failed(libc::EACCES)).is_err());
        assert!(keeps_data(&dir, Ok(())).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }
}
