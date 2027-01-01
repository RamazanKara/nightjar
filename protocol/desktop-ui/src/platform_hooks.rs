//! Platform and media probe hooks injected by `nightjar-desktop` (or `nightjar-webos`) so
//! `nightjar-desktop-ui` remains completely free of `sdl3-sys`, GPU/FFmpeg SDKs, `self_update`,
//! `ring`, `skrifa`, and OS libraries.

#[cfg(test)]
use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};

use crate::conn_test::Outcome as ConnTestOutcome;
use crate::hosts::Waker;
use crate::pin_lock::PinStoreBackend;
use crate::strings::Lang;
use crate::theme::{FontLoaderFn, FontValidateFn, SystemFonts};

/// Proleptic Gregorian civil date to days since 1970-01-01 (Howard Hinnant algorithm).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Pure key event passed from the SDL launcher to the hotkey recorder dialog (`ui/dialogs.rs`)
/// without pulling `sdl3_sys` into `nightjar-desktop-ui`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyInput {
    /// Escape with no modifier held cancels the dialog.
    Cancel,
    /// An un-modified arrow or Enter key moves focus in the dialog.
    Navigate,
    /// A lone modifier key is ignored while waiting for the rest of the chord.
    ModifierOnly,
    /// A valid chord recorded in `nightjar-policy` key-name order (`["CTRL", "ALT", "Q"]`).
    Recorded(Vec<String>),
    /// A physical key whose SDL scancode has no mapping in `nightjar-policy` (`SDL_GetScancodeName`).
    Unsupported { name: String },
}

/// Pure gamepad navigation/hotkey button for the stream menu (`stream_menu`), decoupled from
/// `SDL_GamepadButton`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuNavButton {
    South,
    East,
    West,
    North,
    LeftShoulder,
    RightShoulder,
    Other,
}

/// A touch menu can use a native action sheet. None falls back to the shared popover.
#[cfg(any(target_os = "ios", test))]
pub type GameSheet = fn(u64, &str, &[(&str, bool)], &str) -> Option<crate::ui::MenuOutcome>;

/// Factory hook that opens the persistent cryptographic PIN store under a data directory.
pub type PinStoreHook = fn(&Path) -> Arc<dyn PinStoreBackend>;

/// Only a launcher that owns a writable store can manage this device's memberships.
pub struct PrivateNetworks {
    pub tailscale: bool,
    pub zerotier: bool,
    pub configure: fn(&str, &str, bool) -> Result<(), String>,
    pub remove: fn(&str) -> Result<(), String>,
    pub status: fn() -> String,
    pub sign_in: fn(&str) -> Result<(), String>,
    /// Fetches a fresh sign-in link for a signed-out profile.
    pub login_again: fn(&str) -> Result<String, String>,
}

pub type RoutePreference = fn(&str, bool) -> Result<(), String>;
pub static PRIVATE_NETWORK_ROUTES: OnceLock<RoutePreference> = OnceLock::new();
pub static PRIVATE_NETWORKS: OnceLock<PrivateNetworks> = OnceLock::new();

static LOGIN_GENERATION: AtomicUsize = AtomicUsize::new(0);

/// Invalidate a revealed sign-in code even if the app draws no frames while hidden.
pub fn hide_network_login() {
    LOGIN_GENERATION.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn login_generation() -> usize {
    LOGIN_GENERATION.load(Ordering::Relaxed)
}

/// Whether the app may act as root on the LG TV it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TvRoot {
    /// Every app but Nightjar Root: settings have no row for it.
    NotThisApp,
    /// Homebrew Channel has not answered yet.
    Asking,
    Granted,
    /// Homebrew Channel is missing or has no root access.
    Refused,
}

/// Callbacks provided by `nightjar-desktop` (or `nightjar-webos`) at startup for hardware/platform queries.
#[derive(Clone, Copy)]
pub struct PlatformHooks {
    pub pyrowave_probe: fn(usize, bool, bool) -> Option<Result<(), String>>,
    /// Returns `None` while the GPU probe is still in progress, `Some(true)` if AI enhancement is
    /// supported, `Some(false)` if unavailable.
    pub enhance_probe: fn(usize) -> Option<bool>,
    pub metalfx_supported: fn() -> bool,
    /// Whether the named audio output (empty: the default one) plays 7.1.4.
    pub offers_714: fn(&str) -> bool,
    pub self_update_checks: fn() -> bool,
    /// The package manager that installed this copy and its command for an update.
    pub installed_by: fn() -> Option<(&'static str, &'static str)>,
    pub kms_active: fn() -> bool,
    /// Gamescope and direct KMS fill the output even with a saved Windowed preference.
    pub fills_screen: fn() -> bool,
    /// macOS: whether this run's fullscreen windows go to a Space (started with Window's Own Space).
    pub fullscreen_spaces: fn() -> bool,
    /// `(power_saving_name, high_performance_name)` on Windows multi-GPU systems.
    pub gpu_pair: fn() -> Option<(String, String)>,
    /// Windows, or Linux with PipeWire: "Sound output delay" can change something.
    pub sound_period: fn() -> bool,
    /// A computer where Steam started Nightjar, so Steam's controller layouts reach it.
    pub launched_in_steam: fn() -> bool,
    /// Linux: this computer has an AMD graphics chip, which "AMD low-latency decode" is for.
    pub amd_graphics: fn() -> bool,
    /// The same without a system battery, so "AMD stable clocks" can work.
    pub amd_stable_clocks: fn() -> bool,
    pub video_driver: fn() -> String,
    pub local_day: fn(u64) -> i64,
    /// Puts text on the system clipboard; false when this session has none (a tty, KMSDRM, webOS).
    pub copy_text: fn(&str) -> bool,
    #[cfg(any(target_os = "ios", test))]
    pub game_sheet: GameSheet,
    /// Available OS audio playback device names for the Audio output device picker.
    pub audio_playback_devices: fn() -> Vec<String>,
    /// Available OS audio recording device names for the Microphone device picker.
    pub audio_recording_devices: fn() -> Vec<String>,
    /// Available input channels for the chosen recording device (empty = OS default), macOS only.
    pub audio_recording_channels: fn(&str) -> Vec<AudioInputChannel>,
    /// Whether the OS asks for reduced motion.
    pub reduces_motion: fn() -> bool,
    /// Starts the TCP/UDP connectivity test worker.
    pub conn_test_start: fn(Waker) -> Receiver<ConnTestOutcome>,
    /// Opens the persistent cryptographic PIN store, if supported on this platform.
    pub pin_store: Option<PinStoreHook>,
    /// OS system font discovery and face validator (`(loader, validator)`).
    pub font_loader: Option<(FontLoaderFn, FontValidateFn)>,
    /// The letters of a language's own texts, when `font_loader` takes long to bring all of them.
    /// Runs on the UI thread, so it must answer within a few frames.
    pub first_letters: fn(Lang) -> Option<SystemFonts>,
    /// Whether this device can render HDR calibration patterns (`false` on legacy webOS 4 NDL v1).
    pub hdr_calibration_supported: fn() -> bool,
    /// What Nightjar Root, the app for rooted LG TVs, may do on this one.
    pub tv_root: fn() -> TvRoot,
}

const DEFAULT_HOOKS: PlatformHooks = PlatformHooks {
    #[cfg(test)]
    pyrowave_probe: |_, _, _| {
        PYROWAVE_PROBE_STARTED_FOR_TEST.with(|f| f.set(true));
        None
    },
    #[cfg(not(test))]
    pyrowave_probe: |_, _, _| {
        Some(Err(
            "PyroWave GPU probing is not available on this platform".to_owned(),
        ))
    },
    enhance_probe: |_| Some(false),
    metalfx_supported: || false,
    offers_714: |_| cfg!(windows),
    self_update_checks: || cfg!(windows),
    installed_by: || None,
    kms_active: || false,
    fills_screen: || false,
    fullscreen_spaces: || false,
    gpu_pair: || None,
    #[cfg(test)]
    sound_period: || SOUND_PERIOD_FOR_TEST.with(Cell::get),
    #[cfg(not(test))]
    sound_period: || cfg!(windows),
    #[cfg(test)]
    launched_in_steam: || IN_STEAM_FOR_TEST.with(Cell::get),
    #[cfg(not(test))]
    launched_in_steam: || false,
    #[cfg(test)]
    amd_graphics: || AMD_FOR_TEST.with(Cell::get) != AmdForTest::None,
    #[cfg(not(test))]
    amd_graphics: || false,
    #[cfg(test)]
    amd_stable_clocks: || AMD_FOR_TEST.with(Cell::get) == AmdForTest::Desktop,
    #[cfg(not(test))]
    amd_stable_clocks: || false,
    video_driver: String::new,
    local_day: |secs| (secs / 86_400) as i64,
    #[cfg(test)]
    copy_text: |_| true,
    #[cfg(not(test))]
    copy_text: |_| false,
    #[cfg(test)]
    game_sheet: |menu, title, rows, cancel| {
        GAME_SHEET_FOR_TEST
            .with(Cell::get)
            .and_then(|show| show(menu, title, rows, cancel))
    },
    #[cfg(all(target_os = "ios", not(test)))]
    game_sheet: |_, _, _, _| None,
    audio_playback_devices: Vec::new,
    audio_recording_devices: Vec::new,
    audio_recording_channels: |_| Vec::new(),
    reduces_motion: || false,
    conn_test_start: crate::conn_test::default_start,
    pin_store: None,
    font_loader: None,
    first_letters: |_| None,
    hdr_calibration_supported: || true,
    #[cfg(test)]
    tv_root: || TV_ROOT_FOR_TEST.with(Cell::get),
    #[cfg(not(test))]
    tv_root: || TvRoot::NotThisApp,
};

/// One input channel reported for a multi-input microphone (macOS CoreAudio metadata).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInputChannel {
    pub index: u32,
    pub name: String,
    pub label: u32,
    pub loopback: bool,
}

impl Default for PlatformHooks {
    fn default() -> Self {
        DEFAULT_HOOKS
    }
}

impl PlatformHooks {
    pub(crate) fn windowed_stream(&self, mode: crate::config::WindowMode) -> bool {
        mode == crate::config::WindowMode::Windowed && !(self.fills_screen)()
    }
}

static HOOKS: OnceLock<PlatformHooks> = OnceLock::new();
#[cfg(test)]
thread_local! {
    static PYROWAVE_PROBE_STARTED_FOR_TEST: Cell<bool> = const { Cell::new(false) };
    static SOUND_PERIOD_FOR_TEST: Cell<bool> =
        const { Cell::new(cfg!(any(windows, target_os = "linux"))) };
    static IN_STEAM_FOR_TEST: Cell<bool> = const { Cell::new(false) };
    static AMD_FOR_TEST: Cell<AmdForTest> = const { Cell::new(AmdForTest::None) };
    static GAME_SHEET_FOR_TEST: Cell<Option<GameSheet>> = const { Cell::new(None) };
    static TV_ROOT_FOR_TEST: Cell<TvRoot> = const { Cell::new(TvRoot::NotThisApp) };
}

/// Gives this test's thread the app and the TV `root` says.
#[cfg(test)]
pub(crate) fn set_tv_root_for_test(root: TvRoot) {
    TV_ROOT_FOR_TEST.with(|cell| cell.set(root));
}

/// Gives this test's thread a sound system that takes "Sound output delay", or one that doesn't.
#[cfg(test)]
pub(crate) fn offer_sound_period_for_test(offered: bool) {
    SOUND_PERIOD_FOR_TEST.with(|cell| cell.set(offered));
}

/// Starts Nightjar through Steam for this test's thread, or without it.
#[cfg(test)]
pub(crate) fn start_in_steam_for_test(in_steam: bool) {
    IN_STEAM_FOR_TEST.with(|cell| cell.set(in_steam));
}

/// The computer a test runs on, as the settings for AMD graphics see it.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AmdForTest {
    /// Another maker's graphics.
    None,
    /// AMD graphics and a battery.
    Battery,
    /// AMD graphics on mains power.
    Desktop,
}

/// Gives this test's thread the computer `amd`.
#[cfg(test)]
pub(crate) fn set_amd_for_test(amd: AmdForTest) {
    AMD_FOR_TEST.with(|cell| cell.set(amd));
}

/// Shows the game menus of this test's thread with `show`, in place of the shared popover.
#[cfg(test)]
pub(crate) fn show_game_sheets_for_test(show: GameSheet) {
    GAME_SHEET_FOR_TEST.with(|sheet| sheet.set(Some(show)));
}

/// Registers the real platform/media callbacks from `nightjar-desktop` or `nightjar-webos`.
pub fn register(hooks: PlatformHooks) {
    let _ = HOOKS.set(hooks);
}

pub fn hooks() -> &'static PlatformHooks {
    HOOKS.get().unwrap_or(&DEFAULT_HOOKS)
}

/// Used by `ui/tests.rs` when testing under pure `nightjar-desktop-ui` without `desktop-media`.
#[cfg(test)]
pub(crate) fn pyrowave_probe_started_for_test() -> bool {
    PYROWAVE_PROBE_STARTED_FOR_TEST.with(Cell::get)
}
