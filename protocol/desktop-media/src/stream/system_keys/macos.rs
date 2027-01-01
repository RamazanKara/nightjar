//! "Send system keys" on macOS: while the stream holds the keyboard ([`hold`]: input captured,
//! the setting on, its window in front), the Mac's own shortcuts go to the PC as the keys they
//! are. Command goes as the Windows key, which a Mac PC reads as Command, so Command+Q quits
//! the PC's app and Command+Space opens the PC's Spotlight. `macos_system_keys.m` explains how:
//!
//! - Command shortcuts of the menu bar (Command+Q, Command+W, Command+H, Command+M): a local
//!   event monitor keeps them from the menu after SDL has queued the key, scoped to the stream's
//!   key window and skipped while a text field or IME composition is active.
//! - WindowServer's global shortcuts (Command+Tab, Command+Space, Mission Control, Spaces, the
//!   screenshot keys, input sources): off for the whole login session while held, restoring the
//!   mode that was saved before disabling.
//! - The mouse buttons set to Mission Control, Application windows or Show Desktop go off with
//!   them, though they are no keys: [`mouse_pressed`] opens on the Mac what the button is set to,
//!   and lends the Mac its shortcuts until the stream's window has input again, so the same
//!   button closes it. Off the stream's window a press is another app's and never comes here, so
//!   the Mac has its shortcuts there too, until Command or the like goes down ([`follow_pointer`]).
//!
//! The global shortcuts belong to the session, not the window, so they follow the window's focus
//! through [`hold`] and [`release`], AppKit's deactivation and termination observers, and the
//! [`MacSystemKeysGuard`] teardown guard. A main loop that stopped beating ([`super::alive`]) for
//! [`super::ALIVE_MS`] gives them back to the Mac until it beats again, as the Windows hook lets
//! keys through. A watcher thread retries a refused restore (never giving up while ownership is
//! held); WindowServer itself gives them back when the process ends.

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use super::{
    MAC_HOTKEYS_DISABLE, MacGlobalAction, MacGlobalState, MacMouseAction, MacMouseShortcut,
    mac_lends_to_pointer, mac_mouse_action,
};

unsafe extern "C" {
    fn nj_macos_install_menu_key_monitor(
        held: extern "C" fn() -> bool,
        on_deactivate: extern "C" fn(),
    );
    fn nj_macos_set_held_window(ns_window: *mut c_void);
    fn nj_macos_get_global_hotkeys_mode(out_mode: *mut i32) -> i32;
    fn nj_macos_set_global_hotkeys_mode(mode: i32) -> i32;
    fn nj_macos_mouse_shortcuts(out: *mut MacMouseShortcut, capacity: i32) -> i32;
    fn nj_macos_install_mouse_button_monitor(pressed: extern "C" fn(i32, u32) -> bool);
    fn nj_macos_ask_dock(notification: *const c_char) -> bool;
    fn nj_macos_pointer_over_stream(modifiers: *mut u32) -> bool;
    fn nj_macos_when_input_again(again: extern "C" fn() -> bool, delay: f64);
}

/// The stream holds the keyboard ([`hold`]).
static WANTED: AtomicBool = AtomicBool::new(false);
/// The main loop's last beat, in [`now_ms`] milliseconds.
static BEAT: AtomicU64 = AtomicU64::new(0);
/// When [`follow_pointer`] last looked, in [`now_ms`] milliseconds.
static LOOKED: AtomicU64 = AtomicU64::new(0);

/// The global shortcuts and the watcher thread.
struct Global {
    /// Ownership, saved mode and failure state of WindowServer's global shortcuts.
    state: MacGlobalState,
    /// The watcher thread runs.
    watching: bool,
    /// The mouse buttons macOS has a shortcut on, read when the stream takes the keyboard:
    /// changing one in System Settings takes the focus from the stream.
    mouse: Vec<MacMouseShortcut>,
    /// The log last said the shortcuts go to the PC.
    told_pc: bool,
}

static GLOBAL: Mutex<Global> = Mutex::new(Global {
    state: MacGlobalState::new(),
    watching: false,
    mouse: Vec::new(),
    told_pc: false,
});

/// How often the watcher looks at the beat while the global shortcuts are off.
const WATCH_MS: u64 = 250;
/// How often [`follow_pointer`] looks where the pointer is.
const POINTER_MS: u64 = 50;

fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn global() -> MutexGuard<'static, Global> {
    GLOBAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn beating() -> bool {
    super::beating(now_ms(), BEAT.load(Ordering::Acquire))
}

/// Whether the stream still owns the menu monitor, even while the Dock borrows shortcuts.
pub(in crate::stream) fn wanted() -> bool {
    WANTED.load(Ordering::Acquire)
}

/// The main loop beats once per pass.
pub fn alive() {
    let now = now_ms();
    BEAT.store(now, Ordering::Release);
    if WANTED.load(Ordering::Acquire)
        && now.saturating_sub(LOOKED.load(Ordering::Relaxed)) >= POINTER_MS
        && is_main_thread()
    {
        LOOKED.store(now, Ordering::Relaxed);
        follow_pointer();
    }
}

/// Whether the menu bar's Command shortcuts go to the PC now; AppKit asks at each press with
/// Command held, on the main thread.
extern "C" fn menu_keys_held() -> bool {
    WANTED.load(Ordering::Acquire) && beating()
}

/// The main thread check for clearing the weak `NSWindow` reference safely.
fn is_main_thread() -> bool {
    // SAFETY: `pthread_main_np` takes no arguments and never fails.
    unsafe { libc::pthread_main_np() != 0 }
}

fn release_on_main() {
    // SAFETY: main thread; clears the weak NSWindow reference without touching the window.
    unsafe { nj_macos_set_held_window(std::ptr::null_mut()) };
}

/// AppKit says the app or stream window stopped being frontmost: give the Mac's shortcuts back.
extern "C" fn on_deactivate() {
    release();
}

/// The mouse buttons macOS has a shortcut on now.
fn mouse_shortcuts() -> Vec<MacMouseShortcut> {
    let mut read = [MacMouseShortcut::default(); 16];
    // SAFETY: writes at most the given number of entries.
    let count = unsafe { nj_macos_mouse_shortcuts(read.as_mut_ptr(), read.len() as i32) };
    read[..count as usize]
        .iter()
        .copied()
        .filter(|shortcut| MacMouseAction::from_id(shortcut.id).is_some())
        .collect()
}

/// A mouse button went down on the stream's window; AppKit asks before SDL sees it, on the main
/// thread. Returns whether it was the Mac's: it then never reaches the PC.
extern "C" fn mouse_pressed(button: i32, modifiers: u32) -> bool {
    if !menu_keys_held() {
        return false;
    }
    let action = {
        let global = global();
        // Only what this stream switched off: otherwise WindowServer has had its say already.
        if !global.state.owned_disable() {
            return false;
        }
        mac_mouse_action(&global.mouse, button, modifiers)
    };
    let Some(action) = action else {
        return false;
    };
    // SAFETY: a C string that lives as long as the process; main thread.
    if !unsafe { nj_macos_ask_dock(action.dock_notification().as_ptr()) } {
        global().mouse.clear();
        eprintln!(
            "nightjar: system keys: this macOS has no CoreDockSendNotification; mouse buttons set to Mission Control go to the PC"
        );
        return false;
    }
    {
        let mut global = global();
        global.state.lend();
        follow(&mut global);
    }
    // SAFETY: main thread; installs a local monitor that removes itself.
    unsafe { nj_macos_when_input_again(input_again, DOCK_COVERS) };
    true
}

/// Seconds after which what the Dock opened covers the stream's window.
const DOCK_COVERS: f64 = 0.5;

/// Whether the Mac gets its shortcuts for where the pointer is now; main thread.
fn lends_to_pointer(mouse: &[MacMouseShortcut]) -> bool {
    let mut modifiers = 0;
    // SAFETY: main thread; reads the pointer's place, the held window's frame and the modifiers.
    let over = unsafe { nj_macos_pointer_over_stream(&mut modifiers) };
    mac_lends_to_pointer(mouse, over, modifiers)
}

/// Lends the Mac its shortcuts once the pointer is off the stream, for a player with a mouse
/// button set to one. Main thread; [`input_again`] ends it.
fn follow_pointer() {
    {
        let mut global = global();
        if global.mouse.is_empty()
            || global.state.lent()
            || !global.state.owned_disable()
            || !lends_to_pointer(&global.mouse)
        {
            return;
        }
        global.state.lend();
        follow(&mut global);
    }
    // SAFETY: main thread; installs a local monitor that removes itself.
    unsafe { nj_macos_when_input_again(input_again, 0.0) };
}

/// The stream's window got input while the shortcuts were lent: the PC gets them again, unless
/// the pointer is off the stream and no shortcut begins. Returns whether that is settled.
extern "C" fn input_again() -> bool {
    let mut global = global();
    if global.state.lent() && lends_to_pointer(&global.mouse) {
        return false;
    }
    if global.state.end_loan() {
        follow(&mut global);
    }
    true
}

/// The stream holds the keyboard in `cocoa_window` (its live SDL `NSWindow`), or no longer does.
/// Only `held && !cocoa_window.is_null()` activates; anything else releases. Called on the main
/// thread from the stream's capture/focus handling.
pub fn hold(cocoa_window: *mut c_void, held: bool) {
    let held = held && !cocoa_window.is_null();
    if held {
        alive();
        static MONITOR: Once = Once::new();
        // SAFETY: main thread; installs the local monitors and AppKit observers once.
        MONITOR.call_once(|| unsafe {
            nj_macos_install_menu_key_monitor(menu_keys_held, on_deactivate);
            nj_macos_install_mouse_button_monitor(mouse_pressed);
        });
        // SAFETY: main thread; the window is SDL's live NSWindow.
        unsafe { nj_macos_set_held_window(cocoa_window) };
        if !WANTED.swap(true, Ordering::AcqRel) {
            let mouse = mouse_shortcuts();
            global().mouse = mouse;
        }
    } else {
        // SAFETY: main thread; clears the weak NSWindow reference.
        unsafe { nj_macos_set_held_window(std::ptr::null_mut()) };
        WANTED.store(false, Ordering::Release);
    }
    let mut global = global();
    global.state.end_loan();
    if held && !global.watching && !global.state.disable_unavailable() {
        match std::thread::Builder::new()
            .name("nightjar-mac-keys".into())
            .spawn(watch)
        {
            Ok(_) => global.watching = true,
            Err(error) => {
                // Without the watcher a frozen stream would keep them: leave them on.
                eprintln!(
                    "nightjar: system keys: Command+Tab and the Mac's other shortcuts stay with this Mac: watcher thread: {error}"
                );
                global.state.note_disable_failed();
            }
        }
    }
    follow(&mut global);
}

/// Gives the Mac's global shortcuts back now. Safe from any thread, including a `Drop` or an
/// AppKit notification callback; the weak `NSWindow` reference is cleared only on the main
/// thread.
pub fn release() {
    WANTED.store(false, Ordering::Release);
    if is_main_thread() {
        release_on_main();
    }
    let mut global = global();
    global.state.end_loan();
    follow(&mut global);
}

/// Restores the Mac's global shortcuts when the stream or its event filter drops, even when
/// `Streaming::finish` never runs.
#[derive(Default)]
pub struct MacSystemKeysGuard;

impl MacSystemKeysGuard {
    pub fn new() -> Self {
        Self
    }
}

impl Drop for MacSystemKeysGuard {
    fn drop(&mut self) {
        release();
    }
}

/// The watcher: gives the global shortcuts back while the main loop is stopped, takes them again
/// when it beats, and ends once they are on and nothing holds them.
fn watch() {
    loop {
        std::thread::sleep(Duration::from_millis(WATCH_MS));
        let mut global = global();
        follow(&mut global);
        if !global.state.needs_watcher(WANTED.load(Ordering::Acquire)) {
            global.watching = false;
            return;
        }
    }
}

/// Turns WindowServer's global shortcuts on or off as [`MacGlobalState`] says, and logs whose
/// they are. Lending them says nothing: the pointer may come and go all the time.
fn follow(global: &mut Global) {
    apply(global);
    let to_pc = global.state.owned_disable() || global.state.lent();
    if to_pc != global.told_pc {
        global.told_pc = to_pc;
        eprintln!(
            "nightjar: system keys: Command+Tab, Command+Space and the Mac's other shortcuts {}",
            if to_pc { "go to the PC" } else { "are this Mac's again" }
        );
    }
}

fn apply(global: &mut Global) {
    let wanted = WANTED.load(Ordering::Acquire);
    let Some(action) = global.state.next_action(wanted, beating()) else {
        return;
    };
    match action {
        MacGlobalAction::Disable => {
            let mut current = MAC_HOTKEYS_DISABLE;
            // SAFETY: looks the private calls up once; any thread.
            let read_result = unsafe { nj_macos_get_global_hotkeys_mode(&mut current) };
            if read_result != 0 {
                // Never disable global hot keys when the prior mode cannot be read: otherwise
                // releasing could overwrite a mode another application had set. Menu-bar
                // interception stays active.
                global.state.note_disable_failed();
                if read_result == -1 {
                    eprintln!(
                        "nightjar: system keys: this macOS has no CGSGetGlobalHotKeyOperatingMode; Command+Tab and Command+Space stay with this Mac"
                    );
                } else {
                    eprintln!(
                        "nightjar: system keys: WindowServer would not report the global shortcut mode (CGError {read_result}); Command+Tab and Command+Space stay with this Mac"
                    );
                }
                return;
            }
            let Some(prior) = MacGlobalState::disable_prior(Some(current)) else {
                // Already off before this stream: not ours to claim or restore later.
                return;
            };
            // SAFETY: looks the private calls up once; any thread.
            let result = unsafe { nj_macos_set_global_hotkeys_mode(MAC_HOTKEYS_DISABLE) };
            if result == 0 {
                global.state.note_disabled(prior);
            } else {
                global.state.note_disable_failed();
                if result == -1 {
                    eprintln!(
                        "nightjar: system keys: this macOS has no CGSGetGlobalHotKeyOperatingMode or CGSSetGlobalHotKeyOperatingMode; Command+Tab and Command+Space stay with this Mac"
                    );
                } else {
                    eprintln!(
                        "nightjar: system keys: WindowServer kept Command+Tab and Command+Space with this Mac (CGError {result})"
                    );
                }
            }
        }
        MacGlobalAction::Restore { mode } => {
            // SAFETY: looks the private calls up once; any thread.
            let result = unsafe { nj_macos_set_global_hotkeys_mode(mode) };
            if result == 0 {
                global.state.note_restored();
            } else if global.state.note_restore_failed() {
                eprintln!(
                    "nightjar: system keys: WindowServer has not given Command+Tab and Command+Space back yet (CGError {result}); asking again"
                );
            }
        }
    }
}
