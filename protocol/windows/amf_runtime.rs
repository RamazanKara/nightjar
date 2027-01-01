//! Diagnostics shared by the Windows encoder and the Nightjar HQ scaler.

use libloading::os::windows::Library;
use std::path::{Path, PathBuf};
use windows::Win32::{Foundation::HMODULE, System::LibraryLoader::GetModuleFileNameW};

#[path = "file_version.rs"]
mod file_version;

fn description(path: Option<&Path>, runtime: Option<u64>) -> String {
    let file = path
        .and_then(file_version::read)
        .map(|[a, b, c, d]| format!("{a}.{b}.{c}.{d}"))
        .unwrap_or_else(|| "unknown".into());
    let path = path.unwrap_or(Path::new("unknown")).display();
    let version = runtime
        .map(|v| {
            format!(
                "{}.{}.{}.{}",
                v >> 48,
                (v >> 32) as u16,
                (v >> 16) as u16,
                v as u16
            )
        })
        .unwrap_or_else(|| "unknown".into());
    format!("AMF runtime path={path} file_version={file} amf_version={version}")
}

/// # Safety
/// The library must be the system AMF runtime with the SDK's AMFQueryVersion ABI.
pub(super) unsafe fn inspect(library: Library, log: impl FnOnce(String)) -> (Library, Option<u64>) {
    let handle = library.into_raw();
    // SAFETY: restore ownership immediately, keeping the handle live through the path lookup.
    let library = unsafe { Library::from_raw(handle) };
    let mut version = 0;
    // SAFETY: the caller supplies the AMF library. The output lives through the call.
    let runtime = unsafe {
        library
            .get::<unsafe extern "C" fn(*mut u64) -> i32>(b"AMFQueryVersion\0")
            .ok()
            .filter(|query| query(&mut version) == 0)
            .map(|_| version)
    };
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        use std::os::windows::ffi::OsStringExt;
        let mut buf = vec![0u16; 32768];
        // SAFETY: the library owns this handle and Windows receives the full writable slice.
        let len = unsafe { GetModuleFileNameW(Some(HMODULE(handle as _)), &mut buf) } as usize;
        let path = (0 < len && len < buf.len())
            .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])));
        log(description(path.as_deref(), runtime));
    });
    (library, runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_versions_are_independent() {
        assert_eq!(
            description(None, Some((1 << 48) | (4 << 32) | (30 << 16) | 2)),
            "AMF runtime path=unknown file_version=unknown amf_version=1.4.30.2"
        );
        assert_eq!(
            description(Some(std::path::Path::new("missing.dll")), None),
            "AMF runtime path=missing.dll file_version=unknown amf_version=unknown"
        );
    }
}
