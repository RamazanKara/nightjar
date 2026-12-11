//! Optional system tray icon for "Minimize to system tray" (inspired by `qiin2333/moonlight-qt` #320).
//!
//! On Windows, owns a hidden top-level message window and native `Shell_NotifyIconW` icon on a
//! dedicated thread (handling single/double-click restore, right-click popup menu with Show
//! Nightjar / live Wake relay status / Quit, and `TaskbarCreated` Explorer-restart recovery),
//! removing the icon via `NIM_DELETE` before exit so no orphan icon stays behind.
//! On macOS and Linux, uses SDL3's native `SDL_CreateTray` API (destroyed before `SDL_Quit`),
//! gracefully falling back to disabled (`is_active() == false`) under headless/gamescope/KMS
//! environments so closing the window can never trap the user without a way to reopen.

use std::sync::mpsc::{Receiver, Sender, channel};

use crate::hosts::Waker;
use crate::strings::{tr, trf};
use crate::ui::WakeRelayView;

/// Actions triggered from the system tray icon or its context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// Restore and focus the Nightjar window (single/double-click or "Show Nightjar").
    Show,
    /// Cleanly shut down and exit Nightjar ("Quit").
    Quit,
}

/// Pure policy predicate deciding whether closing the window (`SDL_EVENT_WINDOW_CLOSE_REQUESTED`)
/// should hide Nightjar to the system tray instead of quitting.
///
/// Never hides when the setting is off, when the tray icon is inactive (prevents trapping the user
/// without a way to reopen), under gamescope/KMS, for second-screen companion windows, for
/// CLI/autostream single-shot runs, or when an OS quit (`SDL_EVENT_QUIT`) was requested.
#[allow(clippy::too_many_arguments)]
pub fn should_hide_on_close(
    minimize_to_tray: bool,
    tray_active: bool,
    quit_requested: bool,
    fills_screen: bool,
    second_screen: bool,
    closes_app: bool,
) -> bool {
    minimize_to_tray
        && tray_active
        && !quit_requested
        && !fills_screen
        && !second_screen
        && !closes_app
}

/// Whether a tray watcher is actually present to show the icon: `SDL_CreateTray` succeeding
/// (Windows/macOS native, and SDL's Linux StatusNotifier backend) does not prove a Linux
/// desktop has an `org.kde.StatusNotifierWatcher` to render it — hiding then would trap the
/// window with no way back. The app gate must hide only when this holds:
/// `tray::should_hide_on_close(..., self.tray.is_active() && tray::tray_available(), ...)`
/// in `can_hide_to_tray` (app.rs). On non-Linux the native tray has no watcher to ask.
/// A failed query answers `false` (never hide on a guess). The D-Bus round trip (≤2 s) is
/// cached for the process: watcher presence at startup decides hide-to-tray for the session.
pub fn tray_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        return *AVAILABLE.get_or_init(query_tray_watcher);
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

#[cfg(target_os = "linux")]
fn query_tray_watcher() -> bool {
    {
        use zbus::blocking::{connection::Builder, Proxy};
        let query = || -> zbus::Result<bool> {
            let connection = Builder::session()?
                .method_timeout(std::time::Duration::from_secs(2))
                .build()?;
            let dbus = Proxy::new(
                &connection,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
            )?;
            dbus.call::<_, _, bool>("NameHasOwner", &("org.kde.StatusNotifierWatcher",))
        };
        match query() {
            Ok(present) => present,
            Err(e) => {
                eprintln!("nightjar: tray watcher check failed, not offering hide-to-tray: {e}");
                false
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Formats the live Wake relay status line shown inside the tray menu when the LAN wake relay is
/// enabled or active; returns `None` when the wake relay is completely off.
pub fn wake_relay_tray_label(enabled: bool, status: &WakeRelayView) -> Option<String> {
    if !enabled && !status.running && !status.paused_for_stream {
        return None;
    }
    if status.conflict {
        return Some(tr("Wake relay: running externally").to_owned());
    }
    if status.paused_for_stream {
        return Some(tr("Wake relay: paused while streaming").to_owned());
    }
    if status.running {
        if status.targets > 0 {
            let pcs = if status.targets == 1 {
                tr("1 PC").to_owned()
            } else {
                trf("{} PCs", &[&status.targets])
            };
            return Some(trf("Wake relay: active ({})", &[&pcs]));
        }
        return Some(tr("Wake relay: waiting for PCs").to_owned());
    }
    Some(tr("Wake relay: starting…").to_owned())
}

/// Formats the hover tooltip for the tray icon.
pub fn tray_tooltip(relay_label: Option<&str>) -> String {
    match relay_label {
        Some(line) => format!("Nightjar — {line}"),
        None => "Nightjar".to_owned(),
    }
}

/// Shared localized menu strings and live wake relay status read by the tray backend.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MenuCopy {
    show: String,
    quit: String,
    wake_relay: Option<String>,
    tooltip: String,
}

impl MenuCopy {
    fn current(wake_enabled: bool, wake_status: &WakeRelayView) -> Self {
        let wake_relay = wake_relay_tray_label(wake_enabled, wake_status);
        let tooltip = tray_tooltip(wake_relay.as_deref());
        Self {
            show: tr("Show Nightjar").to_owned(),
            quit: tr("Quit").to_owned(),
            wake_relay,
            tooltip,
        }
    }
}

/// Cross-platform system tray owner managed by `App`.
pub struct SystemTray {
    backend: Option<PlatformTray>,
    rx: Receiver<TrayEvent>,
    tx: Sender<TrayEvent>,
    waker: Waker,
    last_copy: Option<MenuCopy>,
    /// Set once `PlatformTray::create` fails while `want_active` stays true so we log once
    /// instead of retrying at 60–240 Hz; cleared when `want_active` toggles back to `false`.
    create_failed: bool,
}

impl SystemTray {
    pub fn new(waker: Waker) -> Self {
        let (tx, rx) = channel();
        Self {
            backend: None,
            rx,
            tx,
            waker,
            last_copy: None,
            create_failed: false,
        }
    }

    /// True when the OS tray icon is currently registered and clickable.
    pub fn is_active(&self) -> bool {
        self.backend.is_some()
    }

    /// Synchronizes tray presence and menu/tooltip text with `want_active` and wake relay status.
    pub fn sync(&mut self, want_active: bool, wake_enabled: bool, wake_status: &WakeRelayView) {
        self.sync_with(want_active, wake_enabled, wake_status, PlatformTray::create);
    }

    fn sync_with<F>(
        &mut self,
        want_active: bool,
        wake_enabled: bool,
        wake_status: &WakeRelayView,
        create: F,
    ) where
        F: FnOnce(MenuCopy, Sender<TrayEvent>, Waker) -> Result<PlatformTray, String>,
    {
        if !want_active {
            self.destroy();
            self.create_failed = false;
            return;
        }
        let copy = MenuCopy::current(wake_enabled, wake_status);
        if self.backend.is_none() {
            if self.create_failed {
                return;
            }
            match create(copy.clone(), self.tx.clone(), self.waker.clone()) {
                Ok(backend) => {
                    self.backend = Some(backend);
                    self.last_copy = Some(copy);
                }
                Err(why) => {
                    self.create_failed = true;
                    eprintln!("nightjar: system tray unavailable: {why}");
                }
            }
            return;
        }
        if self.last_copy.as_ref() != Some(&copy) {
            if let Some(backend) = self.backend.as_mut() {
                backend.update(copy.clone());
            }
            self.last_copy = Some(copy);
        }
    }

    /// Drains any pending tray events (`Show` / `Quit`).
    pub fn poll(&self) -> Vec<TrayEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Cleanly removes the tray icon and shuts down any helper thread. Must be called before
    /// `SDL_Quit()` on exit so no orphan icon stays in the notification area.
    pub fn destroy(&mut self) {
        if let Some(backend) = self.backend.take() {
            backend.destroy();
        }
        self.last_copy = None;
    }
}

impl Drop for SystemTray {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW,
        IDI_APPLICATION, LoadIconW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
        PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
        SetMenuDefaultItem, SetWindowLongPtrW, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenuEx, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CANCELMODE, WM_CLOSE,
        WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
        WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    const WM_TRAYICON: u32 = WM_APP + 1;
    const WM_UPDATE_TIP: u32 = WM_APP + 2;
    const TRAY_ICON_ID: u32 = 1;
    const CMD_SHOW: usize = 1001;
    const CMD_QUIT: usize = 1002;
    const CMD_WAKE_INFO: usize = 1003;

    struct SharedState {
        copy: Mutex<MenuCopy>,
        tx: Sender<TrayEvent>,
        waker: Waker,
        taskbar_created: u32,
    }

    struct WindowState {
        shared: Arc<SharedState>,
        nid: std::cell::RefCell<Option<NOTIFYICONDATAW>>,
    }

    pub(super) struct PlatformTray {
        hwnd: isize,
        shared: Arc<SharedState>,
        thread: Option<JoinHandle<()>>,
        destroyed: AtomicBool,
    }

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn write_tip(dst: &mut [u16; 128], text: &str) {
        dst.fill(0);
        for (slot, unit) in dst.iter_mut().take(127).zip(text.encode_utf16()) {
            *slot = unit;
        }
    }

    impl PlatformTray {
        pub(super) fn create(
            copy: MenuCopy,
            tx: Sender<TrayEvent>,
            waker: Waker,
        ) -> Result<Self, String> {
            let shared = Arc::new(SharedState {
                copy: Mutex::new(copy),
                tx,
                waker,
                // SAFETY: plain Win32 message name registration.
                taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            });
            let (ready_tx, ready_rx) = channel::<Result<isize, String>>();
            let state_for_thread = shared.clone();
            let thread = std::thread::Builder::new()
                .name("nightjar-tray".into())
                .spawn(move || run_tray_thread(state_for_thread, ready_tx))
                .map_err(|e| format!("could not spawn tray thread: {e}"))?;
            match ready_rx.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(Ok(hwnd)) => Ok(Self {
                    hwnd,
                    shared,
                    thread: Some(thread),
                    destroyed: AtomicBool::new(false),
                }),
                Ok(Err(why)) => {
                    let _ = thread.join();
                    Err(why)
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    // Let the stuck thread go, as voice capture does: joining here
                    // could wait as long as it is stuck.
                    Err("the tray thread (nightjar-tray) did not start within 10 s".into())
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = thread.join();
                    Err("tray thread exited before initializing".into())
                }
            }
        }

        pub(super) fn update(&mut self, copy: MenuCopy) {
            if let Ok(mut guard) = self.shared.copy.lock() {
                *guard = copy;
            }
            if self.hwnd != 0 {
                // SAFETY: posting a custom app message to our own live tray HWND.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(self.hwnd as *mut _)),
                        WM_UPDATE_TIP,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }

        pub(super) fn destroy(mut self) {
            self.shutdown_inner();
        }

        fn shutdown_inner(&mut self) {
            if self.destroyed.swap(true, Ordering::SeqCst) {
                return;
            }
            if self.hwnd != 0 {
                let hwnd = Some(HWND(self.hwnd as *mut _));
                // SAFETY: posts WM_CANCELMODE first so any open TrackPopupMenuEx modal menu on
                // the tray thread dismisses immediately instead of blocking join(), then posts
                // WM_CLOSE so the thread deletes the icon and exits GetMessageW cleanly.
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CANCELMODE, WPARAM(0), LPARAM(0));
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    impl Drop for PlatformTray {
        fn drop(&mut self) {
            self.shutdown_inner();
        }
    }

    fn run_tray_thread(shared: Arc<SharedState>, ready: Sender<Result<isize, String>>) {
        // SAFETY: all Win32 window & tray APIs execute on this dedicated thread.
        unsafe {
            let hmodule = match GetModuleHandleW(None) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready.send(Err(format!("GetModuleHandleW failed: {e}")));
                    return;
                }
            };
            let hinstance = HINSTANCE(hmodule.0);
            let class_name = w!("NightjarSystemTrayWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinstance,
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("Nightjar Tray"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready.send(Err(format!("CreateWindowExW failed: {e}")));
                    return;
                }
            };

            let raw_state = Box::into_raw(Box::new(WindowState {
                shared: shared.clone(),
                nid: std::cell::RefCell::new(None),
            }));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_state as isize);

            // Load embedded Nightjar icon resource ID 1 (from build.rs), falling back to default.
            let icon = LoadIconW(Some(hinstance), PCWSTR(std::ptr::without_provenance(1)))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();

            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: TRAY_ICON_ID,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: WM_TRAYICON,
                hIcon: icon,
                ..Default::default()
            };
            if let Ok(copy) = shared.copy.lock() {
                write_tip(&mut nid.szTip, &copy.tooltip);
            }
            if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(raw_state));
                let _ = DestroyWindow(hwnd);
                let _ = ready.send(Err("Shell_NotifyIconW(NIM_ADD) failed".into()));
                return;
            }
            *(*raw_state).nid.borrow_mut() = Some(nid);
            let _ = ready.send(Ok(hwnd.0 as isize));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            // Guarantee icon removal even if the loop exited unexpectedly.
            if let Some(nid) = (*raw_state).nid.borrow_mut().take() {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(raw_state));
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: `GWLP_USERDATA` holds either 0 or the live `Box<WindowState>` pointer installed
        // in `run_tray_thread` until after `GetMessageW` exits on this exact thread.
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowState;
        if !ptr.is_null() {
            let win_state = unsafe { &*ptr };
            let state = &win_state.shared;
            if msg == WM_TRAYICON {
                let event = (lparam.0 & 0xFFFF) as u32;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        let _ = state.tx.send(TrayEvent::Show);
                        (state.waker)();
                        return LRESULT(0);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        unsafe { show_context_menu(hwnd, state) };
                        return LRESULT(0);
                    }
                    _ => {}
                }
            } else if msg == WM_UPDATE_TIP {
                if let Ok(copy) = state.copy.lock()
                    && let Ok(mut nid_guard) = win_state.nid.try_borrow_mut()
                    && let Some(nid) = nid_guard.as_mut()
                {
                    write_tip(&mut nid.szTip, &copy.tooltip);
                    nid.uFlags = NIF_TIP;
                    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, nid) };
                    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                }
                return LRESULT(0);
            } else if msg == WM_CLOSE {
                if let Ok(mut nid_guard) = win_state.nid.try_borrow_mut()
                    && let Some(nid) = nid_guard.take()
                {
                    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
                }
                let _ = unsafe { DestroyWindow(hwnd) };
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            } else if state.taskbar_created != 0 && msg == state.taskbar_created {
                if let Ok(nid_guard) = win_state.nid.try_borrow()
                    && let Some(nid) = nid_guard.as_ref()
                {
                    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, nid) };
                }
                return LRESULT(0);
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    unsafe fn show_context_menu(hwnd: HWND, state: &SharedState) {
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        let copy = state
            .copy
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| MenuCopy {
                show: tr("Show Nightjar").to_owned(),
                quit: tr("Quit").to_owned(),
                wake_relay: None,
                tooltip: "Nightjar".into(),
            });
        let show_w = wide_null(&copy.show);
        let quit_w = wide_null(&copy.quit);
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW, PCWSTR(show_w.as_ptr()));
            let _ = SetMenuDefaultItem(menu, CMD_SHOW as u32, 0);
            if let Some(wake) = &copy.wake_relay {
                let wake_w = wide_null(wake);
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | MF_GRAYED,
                    CMD_WAKE_INFO,
                    PCWSTR(wake_w.as_ptr()),
                );
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(quit_w.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenuEx(
                menu,
                (TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            match chosen.0 as usize {
                CMD_SHOW => {
                    let _ = state.tx.send(TrayEvent::Show);
                    (state.waker)();
                }
                CMD_QUIT => {
                    let _ = state.tx.send(TrayEvent::Quit);
                    (state.waker)();
                }
                _ => {}
            }
        }
    }
}

#[cfg(target_os = "ios")]
mod platform {
    use super::*;

    pub(super) struct PlatformTray;

    impl PlatformTray {
        pub(super) fn create(
            _copy: MenuCopy,
            _tx: Sender<TrayEvent>,
            _waker: Waker,
        ) -> Result<Self, String> {
            Err("system tray unavailable on iOS".into())
        }

        pub(super) fn update(&mut self, _copy: MenuCopy) {}

        pub(super) fn destroy(self) {}
    }
}

#[cfg(not(any(windows, target_os = "ios")))]
mod platform {
    use super::*;
    use sdl3_sys::everything::*;
    use std::ffi::{CString, c_void};

    struct CallbackData {
        event: TrayEvent,
        tx: Sender<TrayEvent>,
        waker: Waker,
    }

    pub(super) struct PlatformTray {
        tray: *mut SDL_Tray,
        menu: *mut SDL_TrayMenu,
        show_entry: *mut SDL_TrayEntry,
        wake_entry: *mut SDL_TrayEntry,
        quit_entry: *mut SDL_TrayEntry,
        callbacks: Vec<*mut CallbackData>,
    }

    unsafe extern "C" fn on_entry(userdata: *mut c_void, _entry: *mut SDL_TrayEntry) {
        if userdata.is_null() {
            return;
        }
        // SAFETY: `userdata` is a raw `Box::into_raw` pointer owned by `PlatformTray::callbacks`
        // for the entire lifetime of `self.tray` (destroyed before `callbacks` are reclaimed).
        let data = unsafe { &*(userdata as *const CallbackData) };
        let _ = data.tx.send(data.event);
        (data.waker)();
    }

    impl PlatformTray {
        pub(super) fn create(
            copy: MenuCopy,
            tx: Sender<TrayEvent>,
            waker: Waker,
        ) -> Result<Self, String> {
            let tip = CString::new(copy.tooltip.as_str()).unwrap_or_default();
            // Decode Nightjar's bundled logo into an RGBA surface so macOS Cocoa NSStatusItem
            // and Linux StatusNotifierItem/AppIndicator display a visible icon (NULL creates a
            // zero-width invisible item in SDL3's Cocoa backend).
            const ICON_SIZE: usize = 64;
            let rgba = crate::theme::logo_rgba(ICON_SIZE);
            let icon_surface = if rgba.len() == ICON_SIZE * ICON_SIZE * 4 {
                // SAFETY: `rgba` stays alive until `SDL_DestroySurface` runs right after
                // `SDL_CreateTray`, which copies the pixels into its native platform icon.
                unsafe {
                    SDL_CreateSurfaceFrom(
                        ICON_SIZE as i32,
                        ICON_SIZE as i32,
                        SDL_PIXELFORMAT_RGBA32,
                        rgba.as_ptr() as *mut c_void,
                        (ICON_SIZE * 4) as i32,
                    )
                }
            } else {
                std::ptr::null_mut()
            };
            // SAFETY: called on the main SDL thread after `SDL_Init`.
            let tray = unsafe { SDL_CreateTray(icon_surface, tip.as_ptr()) };
            if !icon_surface.is_null() {
                // SAFETY: `icon_surface` was allocated above and is unused after `SDL_CreateTray`.
                unsafe { SDL_DestroySurface(icon_surface) };
            }
            if tray.is_null() {
                return Err(crate::sdl::error());
            }
            let menu = unsafe { SDL_CreateTrayMenu(tray) };
            if menu.is_null() {
                unsafe { SDL_DestroyTray(tray) };
                return Err(crate::sdl::error());
            }
            let mut callbacks = Vec::with_capacity(2);
            let show_c = CString::new(copy.show.as_str()).unwrap_or_default();
            let show_entry =
                unsafe { SDL_InsertTrayEntryAt(menu, -1, show_c.as_ptr(), SDL_TRAYENTRY_BUTTON) };
            if !show_entry.is_null() {
                let ptr = Box::into_raw(Box::new(CallbackData {
                    event: TrayEvent::Show,
                    tx: tx.clone(),
                    waker: waker.clone(),
                }));
                unsafe {
                    SDL_SetTrayEntryCallback(show_entry, Some(on_entry), ptr.cast::<c_void>())
                };
                callbacks.push(ptr);
            }
            let wake_entry = if let Some(wake) = &copy.wake_relay {
                let wake_c = CString::new(wake.as_str()).unwrap_or_default();
                unsafe {
                    SDL_InsertTrayEntryAt(
                        menu,
                        -1,
                        wake_c.as_ptr(),
                        SDL_TRAYENTRY_BUTTON | SDL_TRAYENTRY_DISABLED,
                    )
                }
            } else {
                std::ptr::null_mut()
            };
            unsafe {
                let _ = SDL_InsertTrayEntryAt(menu, -1, std::ptr::null(), SDL_TrayEntryFlags(0));
            }
            let quit_c = CString::new(copy.quit.as_str()).unwrap_or_default();
            let quit_entry =
                unsafe { SDL_InsertTrayEntryAt(menu, -1, quit_c.as_ptr(), SDL_TRAYENTRY_BUTTON) };
            if !quit_entry.is_null() {
                let ptr = Box::into_raw(Box::new(CallbackData {
                    event: TrayEvent::Quit,
                    tx,
                    waker,
                }));
                unsafe {
                    SDL_SetTrayEntryCallback(quit_entry, Some(on_entry), ptr.cast::<c_void>())
                };
                callbacks.push(ptr);
            }
            Ok(Self {
                tray,
                menu,
                show_entry,
                wake_entry,
                quit_entry,
                callbacks,
            })
        }

        pub(super) fn update(&mut self, copy: MenuCopy) {
            let tip = CString::new(copy.tooltip.as_str()).unwrap_or_default();
            let show_c = CString::new(copy.show.as_str()).unwrap_or_default();
            let quit_c = CString::new(copy.quit.as_str()).unwrap_or_default();
            // SAFETY: main-thread SDL tray handles owned by `self`.
            unsafe {
                SDL_SetTrayTooltip(self.tray, tip.as_ptr());
                if !self.show_entry.is_null() {
                    SDL_SetTrayEntryLabel(self.show_entry, show_c.as_ptr());
                }
                if !self.quit_entry.is_null() {
                    SDL_SetTrayEntryLabel(self.quit_entry, quit_c.as_ptr());
                }
                match (&copy.wake_relay, self.wake_entry.is_null()) {
                    (Some(wake), false) => {
                        let wake_c = CString::new(wake.as_str()).unwrap_or_default();
                        SDL_SetTrayEntryLabel(self.wake_entry, wake_c.as_ptr());
                    }
                    (Some(wake), true) => {
                        let wake_c = CString::new(wake.as_str()).unwrap_or_default();
                        self.wake_entry = SDL_InsertTrayEntryAt(
                            self.menu,
                            1,
                            wake_c.as_ptr(),
                            SDL_TRAYENTRY_BUTTON | SDL_TRAYENTRY_DISABLED,
                        );
                    }
                    (None, false) => {
                        SDL_RemoveTrayEntry(self.wake_entry);
                        self.wake_entry = std::ptr::null_mut();
                    }
                    (None, true) => {}
                }
            }
        }

        pub(super) fn destroy(mut self) {
            self.destroy_inner();
        }

        fn destroy_inner(&mut self) {
            if !self.tray.is_null() {
                // SAFETY: main-thread SDL tray destroy before `callbacks` are reclaimed and before `SDL_Quit`.
                unsafe { SDL_DestroyTray(self.tray) };
                self.tray = std::ptr::null_mut();
                self.menu = std::ptr::null_mut();
                self.show_entry = std::ptr::null_mut();
                self.wake_entry = std::ptr::null_mut();
                self.quit_entry = std::ptr::null_mut();
            }
            for ptr in self.callbacks.drain(..) {
                // SAFETY: every pointer came from `Box::into_raw` in `create` and `self.tray` is gone.
                unsafe { drop(Box::from_raw(ptr)) };
            }
        }
    }

    impl Drop for PlatformTray {
        fn drop(&mut self) {
            self.destroy_inner();
        }
    }
}

use platform::PlatformTray;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_on_close_policy_never_traps_user() {
        // Enabled + active tray on normal desktop -> hides to tray.
        assert!(should_hide_on_close(true, true, false, false, false, false));
        // Setting disabled -> quits.
        assert!(!should_hide_on_close(
            false, true, false, false, false, false
        ));
        // Tray inactive/failed -> NEVER hide (would trap the user!).
        assert!(!should_hide_on_close(
            true, false, false, false, false, false
        ));
        // Explicit OS quit / tray Quit -> exits cleanly.
        assert!(!should_hide_on_close(true, true, true, false, false, false));
        // Gamescope / KMS -> never hides.
        assert!(!should_hide_on_close(true, true, false, true, false, false));
        // Second screen companion -> exits with first screen.
        assert!(!should_hide_on_close(true, true, false, false, true, false));
        // CLI `--quit-on-exit` / autostream -> exits cleanly.
        assert!(!should_hide_on_close(true, true, false, false, false, true));
    }

    #[test]
    fn wake_relay_tray_label_reflects_live_status() {
        let idle = WakeRelayView::default();
        assert_eq!(wake_relay_tray_label(false, &idle), None);
        assert_eq!(
            wake_relay_tray_label(true, &idle).as_deref(),
            Some("Wake relay: starting…")
        );

        let active_one = WakeRelayView {
            running: true,
            targets: 1,
            ..Default::default()
        };
        assert_eq!(
            wake_relay_tray_label(true, &active_one).as_deref(),
            Some("Wake relay: active (1 PC)")
        );
        assert_eq!(
            tray_tooltip(wake_relay_tray_label(true, &active_one).as_deref()),
            "Nightjar — Wake relay: active (1 PC)"
        );

        let active_many = WakeRelayView {
            running: true,
            targets: 3,
            ..Default::default()
        };
        assert_eq!(
            wake_relay_tray_label(true, &active_many).as_deref(),
            Some("Wake relay: active (3 PCs)")
        );

        let paused = WakeRelayView {
            running: true,
            paused_for_stream: true,
            ..Default::default()
        };
        assert_eq!(
            wake_relay_tray_label(true, &paused).as_deref(),
            Some("Wake relay: paused while streaming")
        );

        let conflict = WakeRelayView {
            conflict: true,
            ..Default::default()
        };
        assert_eq!(
            wake_relay_tray_label(true, &conflict).as_deref(),
            Some("Wake relay: running externally")
        );
    }

    #[test]
    fn failed_tray_creation_latches_until_setting_toggles_off_and_on() {
        let waker: Waker = std::sync::Arc::new(|| {});
        let mut tray = SystemTray::new(waker);
        let status = WakeRelayView::default();
        let mut attempts = 0usize;

        // Simulating 60-240 Hz per-frame sync calls when OS tray is unavailable: only tries once.
        for _ in 0..10 {
            tray.sync_with(true, false, &status, |_, _, _| {
                attempts += 1;
                Err("no status notifier".into())
            });
        }
        assert_eq!(attempts, 1);
        assert!(!tray.is_active());

        // Disabling `minimize_to_tray` clears the latch without attempting creation.
        tray.sync_with(false, false, &status, |_, _, _| {
            attempts += 1;
            Err("unexpected".into())
        });
        assert_eq!(attempts, 1);

        // Re-enabling tries once more and latches again on failure.
        for _ in 0..5 {
            tray.sync_with(true, false, &status, |_, _, _| {
                attempts += 1;
                Err("still unavailable".into())
            });
        }
        assert_eq!(attempts, 2);
        assert!(!tray.is_active());
    }
}
