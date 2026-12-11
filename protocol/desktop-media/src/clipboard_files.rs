//! Cross-platform OS clipboard file copy/paste (`CF_HDROP` on Windows,
//! `text/uri-list` + `x-special/gnome-copied-files` + Wayland `data-control` on Linux,
//! `NSPasteboard` file URLs on macOS), safe file-offer collection, and RAII temp-staging
//! cleanup for Nightjar Desktop clipboard sync.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rubylight_protocol::clipboard_sync::{
    FileOffer, FileOfferEntry, MAX_CLIPBOARD_FILE_TOTAL_BYTES, MAX_CLIPBOARD_FILES, is_hex_id,
    validate_relative_path,
};

/// Whether a `text/uri-list` payload names at least one local `file:` URI; web URLs do not count.
pub fn names_local_files(uri_list: &str) -> bool {
    uri_list
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .any(|line| {
            line.get(..5)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
        })
}

/// File-related MIME type advertised in a newline-delimited `wl-paste --list-types` response.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaylandFileMime {
    None,
    GnomeCopiedFiles,
    UriList,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn classify_wayland_mime_list(list: &str) -> WaylandFileMime {
    let mut has_uri_list = false;
    for line in list.lines().map(str::trim) {
        if line.eq_ignore_ascii_case("x-special/gnome-copied-files") {
            return WaylandFileMime::GnomeCopiedFiles;
        }
        if line.eq_ignore_ascii_case("text/uri-list") {
            has_uri_list = true;
        }
    }
    if has_uri_list {
        WaylandFileMime::UriList
    } else {
        WaylandFileMime::None
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_macos_has_files_output(output: &str) -> bool {
    let trimmed = output.trim();
    trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
}

/// Parses a `text/uri-list` payload into local filesystem paths, ignoring comments and
/// non-`file://` URLs and percent-decoding UTF-8 segments.
pub fn parse_file_uri_list(uri_list: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw in uri_list.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(rest) = line
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("file://"))
            .map(|_| &line[7..])
        else {
            continue;
        };
        // Strip optional `localhost` authority (`file://localhost/path` -> `/path`).
        let path_part = if let Some(after_local) = rest
            .get(..9)
            .filter(|h| h.eq_ignore_ascii_case("localhost"))
            .map(|_| &rest[9..])
        {
            after_local
        } else if rest.starts_with('/') {
            rest
        } else {
            // Remote host URI (`file://server/share`) is not a local path.
            continue;
        };
        let Some(decoded) = percent_decode(path_part) else {
            continue;
        };
        if !decoded.is_empty() && !decoded.contains('\0') {
            out.push(PathBuf::from(decoded));
        }
    }
    out
}

/// Formats local paths as a CRLF-delimited `text/uri-list` (`file://...`).
pub fn format_file_uri_list(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for path in paths {
        let s = path.to_string_lossy();
        out.push_str("file://");
        out.push_str(&percent_encode_path(&s));
        out.push_str("\r\n");
    }
    out
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_nibble(*bytes.get(i + 1)?)?;
            let lo = hex_nibble(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_path(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(path.len());
    for &b in path.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Decides whether Linux Wayland `data-control` (`zwlr_data_control_manager_v1`) should be
/// enabled by default for clipboard sync: enabled on Wayland sessions unless the user
/// explicitly opted out with `"0"` / `"false"` (matching Moonlight V+ `#317`).
pub fn should_enable_wayland_data_control(
    wayland_display: Option<&str>,
    explicit_env: Option<&str>,
) -> bool {
    let on_wayland = wayland_display.is_some_and(|v| !v.trim().is_empty());
    if !on_wayland {
        return false;
    }
    match explicit_env.map(str::trim) {
        Some("0" | "false" | "FALSE" | "no" | "off") => false,
        Some(_) | None => true,
    }
}

/// On Linux Wayland sessions, ensures `QT_WAYLAND_USE_DATA_CONTROL` / Wayland clipboard
/// data-control hints are active unless explicitly disabled by the user.
#[cfg(target_os = "linux")]
pub fn configure_wayland_data_control() {
    let wl = std::env::var("WAYLAND_DISPLAY").ok();
    let explicit = std::env::var("NIGHTJAR_WAYLAND_DATA_CONTROL").ok();
    if should_enable_wayland_data_control(wl.as_deref(), explicit.as_deref()) {
        // SDL3's Wayland backend binds `zwlr_data_control_manager_v1` /
        // `ext_data_control_manager_v1` when the compositor offers them; env presence alone
        // does not prove SDL bound one, so say what SDL reports instead of claiming active.
        eprintln!(
            "nightjar: clipboard sync: Wayland display present, SDL video driver is {:?}",
            crate::sdl::video_driver()
        );
    }
}

/// Runs `cmd` to completion or kills it after `timeout`, draining both pipes on reader
/// threads (1 MiB kept each) so a hung `osascript`/`wl-paste` never blocks the caller or a
/// full pipe. `None` on spawn failure or timeout. Run from the clipboard paths' own callers;
/// the wait polls, so keep `timeout` generous (5 s at the call sites). Collecting the
/// readers shares that same deadline: a reader that outlives it (the helper exited but a
/// grandchild still holds the pipe open) is abandoned with a warning instead of blocking
/// the caller past the timeout, and the bytes it already read are kept.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_with_timeout(
    mut cmd: std::process::Command,
    timeout: std::time::Duration,
) -> Option<std::process::Output> {
    use std::io::Read;
    use std::sync::{Arc, Mutex};
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    // Readers report back over a channel so collecting them can be bounded by the
    // deadline below (a `JoinHandle::join` cannot be timed out): the receiver is
    // dropped instead, which detaches a reader still blocked on its pipe. Each
    // reader also writes into a buffer shared with the caller, so a collect that
    // times out (a grandchild still holding the pipe) returns the bytes already
    // read instead of discarding them.
    type PipeReader = (Arc<Mutex<Vec<u8>>>, std::sync::mpsc::Receiver<()>);
    let drain = |pipe: Option<Box<dyn Read + Send>>| -> Option<PipeReader> {
        pipe.map(|mut pipe| {
            let kept = Arc::new(Mutex::new(Vec::new()));
            let thread_kept = Arc::clone(&kept);
            let (done, collected) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let mut kept = thread_kept.lock().unwrap();
                            if kept.len() < 1024 * 1024 {
                                let take = (1024 * 1024 - kept.len()).min(n);
                                kept.extend_from_slice(&chunk[..take]);
                            }
                        }
                    }
                }
                let _ = done.send(());
            });
            (kept, collected)
        })
    };
    let out_reader = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err_reader = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                // Dropping the receivers below detaches the reader threads; do not
                // wait on pipes a killed helper's grandchild may still hold.
                eprintln!(
                    "nightjar: clipboard sync: helper timed out after {timeout:?}; abandoning its pipe readers"
                );
                return None;
            }
        }
    };
    let deadline = started + timeout;
    let collect = |reader: Option<PipeReader>| {
        match reader {
            Some((kept, reader)) => {
                match reader
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                {
                    Ok(()) => kept.lock().unwrap().clone(),
                    Err(_) => {
                        eprintln!(
                            "nightjar: clipboard sync: helper exited but a pipe reader outlived the \
                             timeout (a grandchild may hold the pipe); keeping what it already read"
                        );
                        kept.lock().unwrap().clone()
                    }
                }
            }
            None => Vec::new(),
        }
    };
    Some(std::process::Output {
        status,
        stdout: collect(out_reader),
        stderr: collect(err_reader),
    })
}

/// Separator between macOS clipboard paths in `osascript` output: ASCII record separator,
/// which cannot appear meaningfully in a POSIX path (unlike the linefeed it replaces, which
/// corrupted filenames containing newlines, and the `trim` that ate edge spaces).
#[cfg(any(target_os = "macos", test))]
pub(crate) const MACOS_PATH_SEPARATOR: char = '\u{1e}';

/// Splits `osascript` path output on [`MACOS_PATH_SEPARATOR`] with no trimming, so paths
/// with leading/trailing spaces or embedded newlines survive intact.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_macos_path_output(output: &str) -> Vec<PathBuf> {
    // osascript terminates its output with a newline (and the record separator join leaves
    // one trailing separator before it): strip exactly that terminator so the last path
    // keeps any trailing space/newline of its own, and an empty result parses to no paths.
    // Only the LF goes: a trailing CR is the last path's own character (a filename may
    // end in one), never part of the terminator.
    let output = output.strip_suffix('\n').unwrap_or(output);
    output
        .split(MACOS_PATH_SEPARATOR)
        .filter(|part| !part.is_empty() && !part.contains('\0'))
        .map(PathBuf::from)
        .collect()
}

/// Whether the OS clipboard currently holds local file references on Linux (SDL + Wayland
/// `wl-paste`) or macOS (SDL + `NSPasteboard` Finder URLs).
#[cfg(not(windows))]
pub fn has_os_files() -> bool {
    #[cfg(target_os = "linux")]
    {
        has_linux_files()
    }
    #[cfg(target_os = "macos")]
    {
        has_macos_files()
    }
    #[cfg(target_os = "ios")]
    {
        false
    }
}

/// Reads local file paths currently on the OS clipboard (`CF_HDROP` on Windows,
/// `text/uri-list` / `wl-paste` on Linux, `text/uri-list` / NSPasteboard on macOS).
pub fn read_os_files() -> Result<Vec<PathBuf>, String> {
    #[cfg(windows)]
    {
        read_win32_hdrop()
    }
    #[cfg(target_os = "linux")]
    {
        read_linux_files()
    }
    #[cfg(target_os = "macos")]
    {
        read_macos_files()
    }
    #[cfg(target_os = "ios")]
    {
        Ok(Vec::new())
    }
}

/// Places local file paths on the OS clipboard so native `Ctrl+V` / `Cmd+V` pastes them.
pub fn write_os_files(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("cannot write empty file list to clipboard".into());
    }
    #[cfg(windows)]
    {
        write_win32_hdrop(paths)
    }
    #[cfg(target_os = "linux")]
    {
        write_linux_files(paths)
    }
    #[cfg(target_os = "macos")]
    {
        write_macos_files(paths)
    }
    #[cfg(target_os = "ios")]
    {
        let _ = paths;
        Err("File clipboard is not supported on iOS".into())
    }
}

#[cfg(windows)]
struct WinClipboardOpen(windows::Win32::Foundation::HWND);

#[cfg(windows)]
impl WinClipboardOpen {
    fn open() -> Result<Self, String> {
        use windows::core::w;
        use windows::Win32::System::DataExchange::OpenClipboard;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
        };
        // SAFETY: `STATIC` message-only window owns the clipboard while this guard lives.
        unsafe {
            let owner = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            for _ in 0..10 {
                if OpenClipboard(Some(owner)).is_ok() {
                    return Ok(Self(owner));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = DestroyWindow(owner);
            Err("Windows clipboard is busy".into())
        }
    }
}

#[cfg(windows)]
impl Drop for WinClipboardOpen {
    fn drop(&mut self) {
        use windows::Win32::System::DataExchange::CloseClipboard;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        // SAFETY: closes the clipboard and destroys the message-only owner created in `open`.
        unsafe {
            let _ = CloseClipboard();
            let _ = DestroyWindow(self.0);
        }
    }
}

#[cfg(windows)]
fn read_win32_hdrop() -> Result<Vec<PathBuf>, String> {
    use windows::core::w;
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_HDROP: u32 = 15;
    // SAFETY: Standard Win32 OpenClipboard(HWND_MESSAGE) -> GetClipboardData -> GlobalLock.
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP).is_err() {
            return Ok(Vec::new());
        }
        let _open = WinClipboardOpen::open()?;
        let excluded = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        if excluded != 0 && IsClipboardFormatAvailable(excluded).is_ok() {
            return Ok(Vec::new());
        }
        let handle = GetClipboardData(CF_HDROP).map_err(|e| e.to_string())?;
        let global = HGLOBAL(handle.0);
        let size = GlobalSize(global);
        if !(20..=1024 * 1024).contains(&size) {
            return Err("CF_HDROP size out of bounds".into());
        }
        let ptr = GlobalLock(global).cast::<u8>();
        if ptr.is_null() {
            return Err("could not lock CF_HDROP".into());
        }
        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(global);
        decode_dropfiles(&bytes)
    }
}

#[cfg(windows)]
fn write_win32_hdrop(paths: &[PathBuf]) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const CF_HDROP: u32 = 15;
    let dropfiles = encode_dropfiles(paths)?;
    let _open = WinClipboardOpen::open()?;
    // SAFETY: Clipboard is open with a valid HWND_MESSAGE owner window.
    unsafe {
        EmptyClipboard().map_err(|e| e.to_string())?;
        let global =
            GlobalAlloc(GMEM_MOVEABLE, dropfiles.len().max(1)).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(global).cast::<u8>();
        if ptr.is_null() {
            let _ = GlobalFree(Some(global));
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(dropfiles.as_ptr(), ptr, dropfiles.len());
        let _ = GlobalUnlock(global);
        if let Err(e) = SetClipboardData(CF_HDROP, Some(HANDLE(global.0))) {
            let _ = GlobalFree(Some(global));
            return Err(e.to_string());
        }
        Ok(())
    }
}

#[cfg(any(windows, test))]
pub(crate) fn encode_dropfiles(paths: &[PathBuf]) -> Result<Vec<u8>, String> {
    if paths.is_empty() {
        return Err("empty file list".into());
    }
    const HDR: usize = 20;
    let mut out = Vec::with_capacity(HDR + paths.len() * 64);
    out.extend_from_slice(&(HDR as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide = 1
    for path in paths {
        let Some(s) = path.to_str() else {
            return Err("non-UTF-8 path".into());
        };
        if s.is_empty() || s.contains('\0') {
            return Err("invalid path".into());
        }
        for u in s.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

#[cfg(any(windows, test))]
pub(crate) fn decode_dropfiles(bytes: &[u8]) -> Result<Vec<PathBuf>, String> {
    const HDR: usize = 20;
    if bytes.len() < HDR {
        return Err("truncated DROPFILES".into());
    }
    let offset = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let wide = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) != 0;
    if offset < HDR || offset > bytes.len() {
        return Err("invalid DROPFILES offset".into());
    }
    let data = &bytes[offset..];
    let mut out = Vec::new();
    if wide {
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let mut i = 0;
        while i < units.len() {
            let len = units[i..]
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(units.len() - i);
            if len == 0 {
                break;
            }
            out.push(PathBuf::from(String::from_utf16_lossy(&units[i..i + len])));
            i += len + 1;
        }
    } else {
        let mut i = 0;
        while i < data.len() {
            let len = data[i..]
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(data.len() - i);
            if len == 0 {
                break;
            }
            out.push(PathBuf::from(
                String::from_utf8_lossy(&data[i..i + len]).into_owned(),
            ));
            i += len + 1;
        }
    }
    Ok(out)
}

#[cfg(target_os = "linux")]
fn has_linux_files() -> bool {
    use sdl3_sys::everything::*;
    // SAFETY: NUL-terminated MIME types; SDL buffer freed with `SDL_free`.
    unsafe {
        if SDL_HasClipboardData(c"x-special/gnome-copied-files".as_ptr()) {
            return true;
        }
        if SDL_HasClipboardData(c"text/uri-list".as_ptr()) {
            let mut size = 0;
            let data = SDL_GetClipboardData(c"text/uri-list".as_ptr(), &mut size);
            if data.is_null() {
                eprintln!(
                    "nightjar: clipboard sync: could not read the clipboard's files, keeping them: {}",
                    crate::sdl::error()
                );
                return true;
            }
            let list = String::from_utf8_lossy(std::slice::from_raw_parts(data.cast::<u8>(), size))
                .into_owned();
            SDL_free(data);
            return names_local_files(&list);
        }
    }
    // Wayland data-control fallback when SDL lacks focus and cannot see the clipboard offer.
    let mut list_types = std::process::Command::new("wl-paste");
    list_types.arg("--list-types");
    if should_enable_wayland_data_control(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("NIGHTJAR_WAYLAND_DATA_CONTROL")
            .ok()
            .as_deref(),
    ) && let Some(types) = run_with_timeout(list_types, std::time::Duration::from_secs(5))
        && types.status.success()
    {
        let list = String::from_utf8_lossy(&types.stdout);
        match classify_wayland_mime_list(&list) {
            WaylandFileMime::GnomeCopiedFiles => return true,
            WaylandFileMime::UriList => {
                let mut paste = std::process::Command::new("wl-paste");
                paste.args(["--no-newline", "--type", "text/uri-list"]);
                if let Some(output) = run_with_timeout(paste, std::time::Duration::from_secs(5))
                    && output.status.success()
                {
                    let text = String::from_utf8_lossy(&output.stdout);
                    return names_local_files(&text);
                }
            }
            WaylandFileMime::None => {}
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn read_linux_files() -> Result<Vec<PathBuf>, String> {
    use sdl3_sys::everything::*;
    // SAFETY: NUL-terminated MIME types; SDL buffer freed with `SDL_free`.
    unsafe {
        for mime in [c"text/uri-list", c"x-special/gnome-copied-files"] {
            if SDL_HasClipboardData(mime.as_ptr()) {
                let mut size = 0;
                let data = SDL_GetClipboardData(mime.as_ptr(), &mut size);
                if !data.is_null() {
                    let text = String::from_utf8_lossy(std::slice::from_raw_parts(
                        data.cast::<u8>(),
                        size,
                    ))
                    .into_owned();
                    SDL_free(data);
                    let paths = parse_file_uri_list(&text);
                    if !paths.is_empty() {
                        return Ok(paths);
                    }
                }
            }
        }
    }
    // Wayland data-control fallback (`wl-paste`) when SDL lacks focus.
    if should_enable_wayland_data_control(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("NIGHTJAR_WAYLAND_DATA_CONTROL")
            .ok()
            .as_deref(),
    ) {
        for mime in ["text/uri-list", "x-special/gnome-copied-files"] {
            let mut paste = std::process::Command::new("wl-paste");
            paste.args(["--no-newline", "--type", mime]);
            if let Some(output) = run_with_timeout(paste, std::time::Duration::from_secs(5))
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                let paths = parse_file_uri_list(&text);
                if !paths.is_empty() {
                    return Ok(paths);
                }
            }
        }
    }
    Ok(Vec::new())
}

#[cfg(target_os = "linux")]
fn write_linux_files(paths: &[PathBuf]) -> Result<(), String> {
    use sdl3_sys::everything::*;
    let uri_list = format_file_uri_list(paths);
    let gnome = format!("copy\n{}", uri_list.trim_end());
    struct LinuxFiles {
        uri: Vec<u8>,
        gnome: Vec<u8>,
    }
    unsafe extern "C" fn provide(
        userdata: *mut std::ffi::c_void,
        mime: *const std::ffi::c_char,
        size: *mut usize,
    ) -> *const std::ffi::c_void {
        // SAFETY: `userdata` is `Handed<LinuxFiles>` boxed by `hand_over`, alive until `cleanup`.
        let data = unsafe { &(*userdata.cast::<crate::clipboard::Handed<LinuxFiles>>()).value };
        if mime.is_null() {
            unsafe { *size = 0 };
            return std::ptr::null();
        }
        let m = unsafe { std::ffi::CStr::from_ptr(mime) };
        let bytes = if m == c"text/uri-list" {
            &data.uri
        } else if m == c"x-special/gnome-copied-files" {
            &data.gnome
        } else {
            unsafe { *size = 0 };
            return std::ptr::null();
        };
        unsafe { *size = bytes.len() };
        bytes.as_ptr().cast()
    }
    let types = [
        c"text/uri-list".as_ptr(),
        c"x-special/gnome-copied-files".as_ptr(),
    ];
    let mut error = String::new();
    let ok = crate::clipboard::hand_over(
        LinuxFiles {
            uri: uri_list.into_bytes(),
            gnome: gnome.into_bytes(),
        },
        |userdata| {
            // SAFETY: valid callbacks and NUL-terminated MIME types; SDL frees via `cleanup`.
            let set = unsafe {
                SDL_SetClipboardData(
                    Some(provide),
                    Some(crate::clipboard::cleanup::<LinuxFiles>),
                    userdata,
                    types.as_ptr(),
                    types.len(),
                )
            };
            if !set {
                error = crate::sdl::error();
            }
            set
        },
        // SAFETY: main thread, like the set.
        || unsafe {
            SDL_ClearClipboardData();
        },
    );
    if !ok {
        return Err(if error.is_empty() {
            "could not set Linux file clipboard".into()
        } else {
            error
        });
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn has_macos_files() -> bool {
    use sdl3_sys::everything::*;
    // SAFETY: NUL-terminated UTI / MIME names; SDL buffer freed with `SDL_free`.
    unsafe {
        if SDL_HasClipboardData(c"public.file-url".as_ptr())
            || SDL_HasClipboardData(c"NSFilenamesPboardType".as_ptr())
        {
            return true;
        }
        if SDL_HasClipboardData(c"text/uri-list".as_ptr()) {
            let mut size = 0;
            let data = SDL_GetClipboardData(c"text/uri-list".as_ptr(), &mut size);
            if data.is_null() {
                eprintln!(
                    "nightjar: clipboard sync: could not read the clipboard's files, keeping them: {}",
                    crate::sdl::error()
                );
                return true;
            }
            let list = String::from_utf8_lossy(std::slice::from_raw_parts(data.cast::<u8>(), size))
                .into_owned();
            SDL_free(data);
            if names_local_files(&list) {
                return true;
            }
        }
    }
    // Finder populates `NSPasteboard` with `NSURL` file objects (`public.file-url`), which SDL3's
    // MIME query may not surface; check `NSPasteboard` directly to match `read_macos_files()`.
    const HAS_FILES_SCRIPT: &str = r#"use framework "AppKit"
set pb to current application's NSPasteboard's generalPasteboard()
set classes to current application's NSArray's arrayWithObject:(current application's NSURL's |class|())
set opts to current application's NSDictionary's dictionaryWithObject:(true) forKey:(current application's NSPasteboardURLReadingFileURLsOnlyKey)
if (pb's canReadObjectForClasses:classes options:opts) as boolean then
    return "1"
end if
return "0""#;
    let mut probe = std::process::Command::new("osascript");
    probe.args(["-e", HAS_FILES_SCRIPT]);
    if let Some(output) = run_with_timeout(probe, std::time::Duration::from_secs(5))
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        return parse_macos_has_files_output(&text);
    }
    false
}

#[cfg(target_os = "macos")]
fn read_macos_files() -> Result<Vec<PathBuf>, String> {
    // Finder populates `NSPasteboard` with `NSURL` file objects (not `text/uri-list`), so
    // query `NSPasteboard` directly via `osascript` and fall back to SDL `text/uri-list`.
    const READ_SCRIPT: &str = r#"use framework "AppKit"
set pb to current application's NSPasteboard's generalPasteboard()
set classes to current application's NSArray's arrayWithObject:(current application's NSURL's |class|())
set opts to current application's NSDictionary's dictionaryWithObject:(true) forKey:(current application's NSPasteboardURLReadingFileURLsOnlyKey)
set urls to pb's readObjectsForClasses:classes options:opts
if urls is missing value then return ""
set outLines to {}
repeat with u in urls
    set p to (u's |path|()) as text
    if p is not "" then set end of outLines to p
end repeat
set AppleScript's text item delimiters to (ASCII character 30)
return outLines as text"#;
    let mut read = std::process::Command::new("osascript");
    read.args(["-e", READ_SCRIPT]);
    if let Some(output) = run_with_timeout(read, std::time::Duration::from_secs(5))
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        let paths = parse_macos_path_output(&text);
        if !paths.is_empty() {
            return Ok(paths);
        }
    }
    use sdl3_sys::everything::*;
    // SAFETY: NUL-terminated MIME type; SDL buffer freed with `SDL_free`.
    unsafe {
        if SDL_HasClipboardData(c"text/uri-list".as_ptr()) {
            let mut size = 0;
            let data = SDL_GetClipboardData(c"text/uri-list".as_ptr(), &mut size);
            if !data.is_null() {
                let text =
                    String::from_utf8_lossy(std::slice::from_raw_parts(data.cast::<u8>(), size))
                        .into_owned();
                SDL_free(data);
                return Ok(parse_file_uri_list(&text));
            }
        }
    }
    Ok(Vec::new())
}

#[cfg(target_os = "macos")]
fn write_macos_files(paths: &[PathBuf]) -> Result<(), String> {
    // Pass paths strictly via `argv` (`on run argv`) so arbitrary filenames (quotes, newlines,
    // backslashes) can never inject into AppleScript source text.
    const WRITE_SCRIPT: &str = r#"use framework "AppKit"
on run argv
    set pb to current application's NSPasteboard's generalPasteboard()
    pb's clearContents()
    set urls to current application's NSMutableArray's array()
    repeat with p in argv
        set u to current application's NSURL's fileURLWithPath:(p as text)
        urls's addObject:u
    end repeat
    pb's writeObjects:urls
end run"#;
    let mut cmd = std::process::Command::new("osascript");
    cmd.args(["-e", WRITE_SCRIPT, "--"]);
    for path in paths {
        cmd.arg(path);
    }
    match run_with_timeout(cmd, std::time::Duration::from_secs(5)) {
        Some(output) if output.status.success() => Ok(()),
        _ => Err("could not write file URLs to NSPasteboard".into()),
    }
}

/// Safe local file offer collection for outbound client -> host clipboard file copy.
pub struct LocalFileOffer {
    pub offer: FileOffer,
    pub paths: Vec<Option<PathBuf>>,
}

impl LocalFileOffer {
    pub fn collect(roots: &[PathBuf]) -> Result<Self, String> {
        if roots.is_empty() {
            return Err("no files selected".into());
        }
        let mut entries = Vec::new();
        let mut paths = Vec::new();
        let mut total_size: u64 = 0;
        for root in roots {
            let meta = fs::symlink_metadata(root).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) {
                return Err("symlinks cannot be synced over clipboard".into());
            }
            let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
                return Err("invalid file name".into());
            };
            if !validate_relative_path(name) {
                return Err(format!("unsafe file name: {name}"));
            }
            if meta.is_file() {
                if entries.len() >= MAX_CLIPBOARD_FILES {
                    return Err("too many files".into());
                }
                let size = meta.len();
                total_size = total_size
                    .checked_add(size)
                    .filter(|&s| s <= MAX_CLIPBOARD_FILE_TOTAL_BYTES)
                    .ok_or_else(|| "clipboard files exceed size limit".to_owned())?;
                entries.push(FileOfferEntry {
                    path: name.to_owned(),
                    size,
                    dir: false,
                    mtime: file_mtime(&meta),
                });
                paths.push(Some(root.clone()));
            } else if meta.is_dir() {
                walk_dir(root, name, 1, &mut entries, &mut paths, &mut total_size)?;
            }
        }
        if entries.is_empty() {
            return Err("no regular files to sync".into());
        }
        let id = random_hex_64();
        let offer = FileOffer {
            version: FileOffer::VERSION,
            id,
            source: "clipboard".into(),
            total_size,
            expires_in: 3600,
            files: entries,
        };
        if !offer.validate() {
            return Err("file offer validation failed".into());
        }
        Ok(Self { offer, paths })
    }
}

fn random_hex_64() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(64);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for _ in 0..4 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64),
        );
        for b in h.finish().to_le_bytes() {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn file_mtime(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn walk_dir(
    dir: &Path,
    prefix: &str,
    depth: usize,
    entries: &mut Vec<FileOfferEntry>,
    paths: &mut Vec<Option<PathBuf>>,
    total_size: &mut u64,
) -> Result<(), String> {
    if depth > 32 || entries.len() >= MAX_CLIPBOARD_FILES {
        return Err("directory depth or file count exceeded".into());
    }
    let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    entries.push(FileOfferEntry {
        path: prefix.to_owned(),
        size: 0,
        dir: true,
        mtime: file_mtime(&meta),
    });
    paths.push(None);
    let mut kids: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .collect();
    kids.sort_by_key(|e| e.file_name());
    for kid in kids {
        let p = kid.path();
        let Ok(m) = fs::symlink_metadata(&p) else {
            continue;
        };
        if is_symlink_or_reparse(&m) {
            continue;
        }
        let Some(name) = kid.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let wire = format!("{prefix}/{name}");
        if !validate_relative_path(&wire) {
            continue;
        }
        if m.is_dir() {
            walk_dir(&p, &wire, depth + 1, entries, paths, total_size)?;
        } else if m.is_file() {
            if entries.len() >= MAX_CLIPBOARD_FILES {
                return Err("too many files".into());
            }
            let sz = m.len();
            *total_size = total_size
                .checked_add(sz)
                .filter(|&s| s <= MAX_CLIPBOARD_FILE_TOTAL_BYTES)
                .ok_or_else(|| "clipboard files exceed size limit".to_owned())?;
            entries.push(FileOfferEntry {
                path: wire,
                size: sz,
                dir: false,
                mtime: file_mtime(&m),
            });
            paths.push(Some(p));
        }
    }
    Ok(())
}

static STAGING_NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Staging leaves held by a live guard in this process: a sweep never touches one,
/// however old the clipboard files in it still are.
static LIVE_STAGING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

/// How long a staging leaf may sit before a later guard creation sweeps it, when
/// no live guard holds it (a leaf whose guard was dropped with the process).
const STALE_STAGING_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

fn staging_is_live(dir: &Path) -> bool {
    LIVE_STAGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(dir)
}

/// Sweeps stale staging leaves under `base`: unheld, real directories older than
/// [`STALE_STAGING_AGE`] only. Links are never followed or removed.
fn sweep_stale_staging_at(base: &Path, now: std::time::SystemTime) {
    let Ok(entries) = fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if staging_is_live(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            continue;
        }
        let stale = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > STALE_STAGING_AGE);
        if stale {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn random_hex_16() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut h = RandomState::new().build_hasher();
    h.write_u64(
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    let mut out = String::with_capacity(16);
    for b in h.finish().to_le_bytes() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn create_private_dir(path: &Path) -> Result<(), std::io::Error> {
    // Linux & macOS (Unix): create private 0o700 staging directory.
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    // Windows (non-Unix): inherit per-user temp directory ACLs.
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

fn verify_staging_dir(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&meta) {
        return Err("staging directory cannot be a symlink".into());
    }
    if !meta.is_dir() {
        return Err("staging path is not a directory".into());
    }
    // Linux & macOS (Unix): enforce current-user ownership and 0o700 permissions on shared /tmp.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: `geteuid` is always safe and returns the effective UID of this process.
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid {
            return Err("staging directory is owned by another user".into());
        }
        if (meta.mode() & 0o077) != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// RAII temp-staging directory on Nightjar Desktop for host-copied files.
pub struct ClientStagingGuard {
    dir: PathBuf,
}

impl ClientStagingGuard {
    pub fn create(offer_id: &str) -> Result<Self, String> {
        if !is_hex_id(offer_id, 16, 128) {
            return Err("invalid offer id".into());
        }
        // Linux & macOS (Unix): namespace staging base directory by effective UID on shared /tmp.
        #[cfg(unix)]
        let base_name = {
            // SAFETY: `geteuid` is always safe and returns the effective UID of this process.
            let uid = unsafe { libc::geteuid() };
            format!("nightjar-clipboard-files-{uid}")
        };
        // Windows (non-Unix): %TEMP% is already per-user.
        #[cfg(not(unix))]
        let base_name = "nightjar-clipboard-files".to_owned();
        let base = std::env::temp_dir().join(base_name);
        match create_private_dir(&base) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        verify_staging_dir(&base)?;
        // Arm-time sweep: leaves a stopped process left behind (a live guard's
        // leaf, however old, is never swept).
        sweep_stale_staging_at(&base, std::time::SystemTime::now());

        // Unique per-staging nonce prevents dropping a replaced guard for the same `offer_id`
        // from deleting freshly downloaded files, and prevents pre-created path collisions.
        let seq = STAGING_NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let leaf = format!("{offer_id}-{}-{seq}-{}", std::process::id(), random_hex_16());
        let dir = base.join(leaf);
        create_private_dir(&dir).map_err(|e| e.to_string())?;
        verify_staging_dir(&dir)?;
        LIVE_STAGING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(dir.clone());
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn safe_join(&self, rel: &str) -> Result<PathBuf, String> {
        if !validate_relative_path(rel) {
            return Err(format!("unsafe relative path: {rel}"));
        }
        verify_staging_dir(&self.dir)?;
        let mut p = self.dir.clone();
        for seg in rel.split('/') {
            p.push(seg);
            match fs::symlink_metadata(&p) {
                Ok(meta) if is_symlink_or_reparse(&meta) => {
                    return Err("symlink component in staging path".into());
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        if !p.starts_with(&self.dir) {
            return Err("path escaped staging root".into());
        }
        Ok(p)
    }

    /// Creates a relative directory inside the staging root (`0o700` on Unix) while rejecting
    /// symlink or reparse components.
    pub fn create_dir(&self, rel: &str) -> Result<PathBuf, String> {
        if !validate_relative_path(rel) {
            return Err(format!("unsafe relative path: {rel}"));
        }
        verify_staging_dir(&self.dir)?;
        let mut p = self.dir.clone();
        for seg in rel.split('/') {
            p.push(seg);
            match create_private_dir(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
            verify_staging_dir(&p)?;
        }
        Ok(p)
    }

    /// Creates a brand-new regular file inside the staging root (`0o600` + `O_NOFOLLOW` on Unix)
    /// while refusing any symlink or reparse components.
    pub fn create_file(&self, rel: &str) -> Result<fs::File, String> {
        let dest = self.safe_join(rel)?;
        if let Some((parent_rel, _)) = rel.rsplit_once('/') {
            self.create_dir(parent_rel)?;
        }
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        // Linux & macOS (Unix): create staged files 0o600 with O_NOFOLLOW to refuse symlinks.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        opts.open(&dest).map_err(|e| e.to_string())
    }

    pub fn top_level_paths(&self, offer: &FileOffer) -> Result<Vec<PathBuf>, String> {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for entry in &offer.files {
            if !validate_relative_path(&entry.path) {
                return Err("unsafe path".into());
            }
            let top = entry.path.split('/').next().unwrap();
            let lower = top.to_ascii_lowercase();
            if !seen.contains(&lower) {
                seen.push(lower);
                out.push(self.dir.join(top));
            }
        }
        Ok(out)
    }
}

impl Drop for ClientStagingGuard {
    fn drop(&mut self) {
        LIVE_STAGING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.dir);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_list_round_trips_percent_encoding_and_ignores_non_file_urls() {
        let parsed = parse_file_uri_list(
            "# comment\r\nhttps://example.com/a.png\r\nfile:///tmp/my%20file.txt\r\nfile://localhost/home/u/doc%231.pdf\r\nfile://remote/share/x.bin\r\n",
        );
        assert_eq!(
            parsed,
            vec![
                PathBuf::from("/tmp/my file.txt"),
                PathBuf::from("/home/u/doc#1.pdf"),
            ]
        );
        let formatted = format_file_uri_list(&parsed);
        assert_eq!(parse_file_uri_list(&formatted), parsed);
    }

    #[test]
    fn wayland_data_control_defaults_on_for_wayland_and_respects_explicit_opt_out() {
        assert!(should_enable_wayland_data_control(Some("wayland-0"), None));
        assert!(should_enable_wayland_data_control(
            Some("wayland-1"),
            Some("1")
        ));
        assert!(!should_enable_wayland_data_control(
            Some("wayland-0"),
            Some("0")
        ));
        assert!(!should_enable_wayland_data_control(
            Some("wayland-0"),
            Some("false")
        ));
        assert!(!should_enable_wayland_data_control(None, None));
        assert!(!should_enable_wayland_data_control(Some(""), None));
    }

    #[test]
    fn dropfiles_and_staging_guard_enforce_bounds_and_cleanup() {
        let paths = vec![
            PathBuf::from(r"C:\Temp\a.txt"),
            PathBuf::from(r"C:\Temp\b.bin"),
        ];
        let encoded = encode_dropfiles(&paths).unwrap();
        assert_eq!(decode_dropfiles(&encoded).unwrap(), paths);

        let id = "abcdef0123456789abcdef0123456789";
        let root;
        {
            let guard = ClientStagingGuard::create(id).unwrap();
            root = guard.dir.clone();
            assert!(guard.safe_join("../bad.txt").is_err());
            let ok = guard.safe_join("sub/ok.txt").unwrap();
            fs::create_dir_all(ok.parent().unwrap()).unwrap();
            fs::write(&ok, b"ok").unwrap();
            assert!(ok.exists());
        }
        assert!(!root.exists());
    }

    #[test]
    fn staging_sweep_removes_stale_leaves_but_never_live_ones() {
        let base = std::env::temp_dir().join(format!(
            "nightjar-staging-sweep-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let stale = base.join("stale-leaf");
        let live = base.join("live-leaf");
        fs::create_dir_all(&stale).unwrap();
        fs::create_dir_all(&live).unwrap();
        LIVE_STAGING.lock().unwrap().insert(live.clone());
        let now = std::time::SystemTime::now();
        sweep_stale_staging_at(&base, now);
        assert!(stale.exists() && live.exists(), "fresh leaves stay");
        sweep_stale_staging_at(&base, now + std::time::Duration::from_secs(25 * 60 * 60));
        assert!(!stale.exists(), "an unheld stale leaf is swept");
        assert!(live.exists(), "a live guard's leaf is never swept");
        LIVE_STAGING.lock().unwrap().remove(&live);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn re_receiving_same_offer_id_uses_distinct_staging_dirs_and_preserves_new_files() {
        let id = "abcdef0123456789abcdef0123456789";
        let first = ClientStagingGuard::create(id).unwrap();
        let second = ClientStagingGuard::create(id).unwrap();
        assert_ne!(first.dir(), second.dir());

        let first_dir = first.dir().to_path_buf();
        let second_file = second.safe_join("sub/report.txt").unwrap();
        {
            use std::io::Write;
            let mut f = second.create_file("sub/report.txt").unwrap();
            f.write_all(b"fresh").unwrap();
        }
        assert!(second_file.exists());

        // Dropping the old guard for the same offer_id must NOT delete the new guard's files.
        drop(first);
        assert!(!first_dir.exists());
        assert!(second_file.exists());
        assert_eq!(fs::read(&second_file).unwrap(), b"fresh");

        // Linux & macOS (Unix): verify 0o700/0o600 permissions and symlink refusal.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let dir_mode = fs::symlink_metadata(second.dir()).unwrap().mode() & 0o777;
            let sub_mode = fs::symlink_metadata(second.dir().join("sub"))
                .unwrap()
                .mode()
                & 0o777;
            let file_mode = fs::symlink_metadata(&second_file).unwrap().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(sub_mode, 0o700);
            assert_eq!(file_mode, 0o600);

            // Symlink component inside staging must be rejected by safe_join, create_dir, and create_file.
            let link_path = second.dir().join("link_dir");
            std::os::unix::fs::symlink(std::env::temp_dir(), &link_path).unwrap();
            assert!(second.safe_join("link_dir/escape.txt").is_err());
            assert!(second.create_dir("link_dir/nested").is_err());
            assert!(second.create_file("link_dir/escape.txt").is_err());
        }
    }

    #[test]
    fn wayland_mime_classification_and_macos_pasteboard_probe_parsing() {
        assert_eq!(
            classify_wayland_mime_list("text/plain\nx-special/gnome-copied-files\ntext/uri-list\n"),
            WaylandFileMime::GnomeCopiedFiles
        );
        assert_eq!(
            classify_wayland_mime_list("text/plain;charset=utf-8\nTEXT/URI-LIST\n"),
            WaylandFileMime::UriList
        );
        assert_eq!(
            classify_wayland_mime_list("text/plain\nimage/png\n"),
            WaylandFileMime::None
        );
        assert_eq!(classify_wayland_mime_list(""), WaylandFileMime::None);

        assert!(parse_macos_has_files_output("1\n"));
        assert!(parse_macos_has_files_output("true\n"));
        assert!(!parse_macos_has_files_output("0\n"));
        assert!(!parse_macos_has_files_output("false\n"));
        assert!(!parse_macos_has_files_output(""));

        // macOS paths split on the record separator only: spaces and newlines inside a
        // filename survive (the old linefeed-join + trim corrupted both).
        let joined = format!(
            "/tmp/a b.txt{MACOS_PATH_SEPARATOR}/tmp/line\nbreak.txt{MACOS_PATH_SEPARATOR} /tmp/padded.txt "
        );
        assert_eq!(
            parse_macos_path_output(&joined),
            vec![
                PathBuf::from("/tmp/a b.txt"),
                PathBuf::from("/tmp/line\nbreak.txt"),
                PathBuf::from(" /tmp/padded.txt "),
            ]
        );
        // osascript's trailing newline (after the final separator) changes nothing, and a
        // lone newline is an empty result, not one path named "\n".
        assert_eq!(parse_macos_path_output(&format!("{joined}\n")), parse_macos_path_output(&joined));
        assert!(parse_macos_path_output("\n").is_empty());
        // A filename whose last character is a CR keeps it: only osascript's LF
        // terminator is stripped, so the CR is never mistaken for half of a CRLF.
        assert_eq!(
            parse_macos_path_output("/tmp/carriage.txt\r\n"),
            vec![PathBuf::from("/tmp/carriage.txt\r")]
        );
        assert_eq!(
            parse_macos_path_output("/tmp/carriage.txt\r"),
            vec![PathBuf::from("/tmp/carriage.txt\r")]
        );

        // `x-special/gnome-copied-files` carries a `copy`/`cut` header line before `file://` URIs.
        assert_eq!(
            parse_file_uri_list("copy\nfile:///home/deck/report%201.pdf\n"),
            vec![PathBuf::from("/home/deck/report 1.pdf")]
        );
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn run_with_timeout_captures_output_and_bounds_readers_when_a_grandchild_holds_the_pipe() {
        let mut echo_cmd = std::process::Command::new("sh");
        echo_cmd.arg("-c").arg("echo hello");
        let echo = run_with_timeout(echo_cmd, std::time::Duration::from_secs(5))
            .expect("echo helper succeeds");
        assert!(echo.status.success());
        assert_eq!(echo.stdout, b"hello\n");

        // The helper exits at once, but a background grandchild inherits its stdout
        // pipe for 5 s: the old unbounded reader join hung the caller for all of it,
        // past the 500 ms timeout. The bounded collect returns at the deadline.
        let started = std::time::Instant::now();
        let mut held_cmd = std::process::Command::new("sh");
        held_cmd
            .arg("-c")
            .arg("(sleep 5; echo late) & echo ready");
        let held = run_with_timeout(held_cmd, std::time::Duration::from_millis(500))
            .expect("helper exited successfully");
        assert!(held.status.success());
        // The deadline collect keeps the bytes the reader already drained, instead
        // of discarding them with the abandoned reader: `ready` was printed before
        // the helper exited, the grandchild's late output is the part left behind.
        assert_eq!(held.stdout, b"ready\n");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "caller must not wait for the grandchild-held pipe: {:?}",
            started.elapsed()
        );
    }
}
