//! Controllers through SDL3: every gamepad is opened at once so it can drive the launcher,
//! and during a stream each one is a host controller with rumble, trigger rumble, motion,
//! touchpad, battery and LED.
//!
//! The mapping (button flags, stick inversion, trigger scaling, motion units, controller
//! types and capabilities, the Start+Select+LB+RB quit combo) follows moonlight-qt's
//! `app/streaming/input/gamepad.cpp` (GPL-3.0, Cameron Gutman and contributors). The other quit
//! combos and the stream menu's controller mouse switch are ported from Moonlight V+ PC
//! (qiin2333/moonlight-qt).

use crate::config::SteamControllerDirect;
use crate::controller_layers::MappingLayers;
use crate::pads_view::{PadEntry, PadsView};
use crate::strings::{en, trf};
use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{motion_type, touch_event};
use nightjar_policy::controller::pad_shortcut::Combo;
use nightjar_policy::controllers::Controllers;
use sdl3_sys::everything::*;

pub use crate::gamepad_types::*;

#[cfg(target_os = "macos")]
mod apple_puck;
mod arbitration;
mod arrival;
mod audio;
mod controls;
pub(crate) mod local_outputs;
pub(crate) mod pad;
mod players;
mod protocol;
mod steam_deck_grips;
mod steam_deck_imu;
#[cfg(any(target_os = "ios", target_os = "tvos", test))]
pub(crate) mod trigger_modes;
#[cfg(any(windows, test))]
mod trigger_motors;

pub use pad::Pad;
pub use protocol::LaunchControllers;

#[cfg(test)]
use pad::GUIDE_TAP;
use pad::{Guide, ShortcutRules};
pub(crate) use protocol::{HOST_RUMBLE_MS, device_motion};
use protocol::{battery_left, send_battery, send_state};
#[cfg(test)]
use protocol::{describe, trigger_effect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TriggerSide {
    pub(super) mode: u8,
    pub(super) params: [u8; 10],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ControllerTriggers {
    pub(super) left: Option<TriggerSide>,
    pub(super) right: Option<TriggerSide>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TriggerMemory(pub(super) [ControllerTriggers; MAX_PADS]);

impl Default for TriggerMemory {
    fn default() -> Self {
        Self([ControllerTriggers::default(); MAX_PADS])
    }
}

impl TriggerMemory {
    fn forget(&mut self, slot: u8) {
        if let Some(triggers) = self.0.get_mut(usize::from(slot)) {
            *triggers = ControllerTriggers::default();
        }
    }
}

/// Why [`Gamepads::added`] left a controller out.
#[derive(Debug, PartialEq)]
pub enum NotOpened {
    /// SDL could not open it; SDL's error.
    Failed(String),
    /// All [`MAX_PADS`] controllers the host takes are connected.
    Limit,
}

impl NotOpened {
    /// What the user is told.
    pub fn message(&self) -> String {
        match self {
            NotOpened::Failed(error) => trf("Controller could not be opened: {}", &[error]),
            NotOpened::Limit => trf("Controller limit reached: {} are connected", &[&MAX_PADS]),
        }
    }
}

/// What a controller asked the UI to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The quit combo (none unless the settings choose one): leave the stream.
    Quit,
    Menu,
    Mouse(bool),
    /// A combo sends its saved keyboard shortcut ([`Gamepads::shortcut_of`]).
    Shortcut(Combo),
}

/// Time a short wheel tap stays down for games polling at 30–60 Hz.
pub const RADIAL_START_TAP_HOLD: std::time::Duration = std::time::Duration::from_millis(55);

/// A HID batch can include several controllers before the main loop sees the first press.
#[derive(Default)]
pub(crate) struct WheelCapture {
    pub(crate) local_only: bool,
    pub(crate) button: u32,
    pub(crate) owner: Option<u32>,
}

#[derive(Default)]
pub struct Gamepads {
    pub pads: Vec<Pad>,
    /// Devices made by the host here. Never feed an output back into its own stream.
    local_outputs: Vec<SDL_JoystickID>,
    filter_outputs: bool,
    launcher_target: Option<(std::net::SocketAddr, bool)>,
    #[cfg(windows)]
    output_checks: local_outputs::Checks,
    pub swap_face_buttons: bool,
    pub motion: bool,
    /// iPhone and iPad: the device's own gyro stands in for player one's ("Use device motion
    /// sensors" with Motion controls).
    device_motion: bool,
    /// The main mappings, by controller model. A stream's own are over them in `layers`.
    pub mappings: std::collections::BTreeMap<String, Mapping>,
    /// The PC's and the game's remaps of the stream these controllers play ([`Self::set_layers`]).
    layers: MappingLayers,
    back_opens_menu: bool,
    quit_combo: crate::config::GamepadQuitCombo,
    /// The settings' "Buttons to show/hide the Control Center" (Start+Back unless chosen otherwise).
    menu_combo: crate::config::GamepadMenuCombo,
    menu_buttons: nightjar_policy::stream_menu::Buttons,
    /// The keyboard shortcuts the combos send, for a stream with any assigned.
    shortcuts: Vec<(Combo, crate::shortcuts::Shortcut)>,
    /// User-defined button combinations that hold a PC button (`nightjar#471`). Empty by default.
    button_combos: Vec<nightjar_policy::controller::pad_combo::Rule>,
    /// Keyboard shortcut fired when a pending button combination expires in `guide_tick_mode`.
    pending_tick_shortcut: Option<Combo>,
    /// Something of Nightjar's own is over the game, so no combo runs ([`Self::pause_shortcuts`]).
    shortcuts_paused: bool,
    mouse_emulation: bool,
    analog_scrolling: crate::config::AnalogScrolling,
    mouse_fixed_step: bool,
    mouse_emulation_sensitivity: u32,
    /// The picture's lines the controller mouse's speed goes by ([`Self::set_mouse_lines`]).
    mouse_lines: i32,
    touchpad_as_mouse: bool,
    /// Feedback is held back while the stream menu, focus or streaming state does not allow it.
    feedback_suppressed: std::cell::Cell<bool>,
    /// The last adaptive trigger effect per controller number, kept while feedback is off.
    trigger_memory: std::cell::RefCell<TriggerMemory>,
    /// The light and the motion rates the game asked of each controller number.
    asked: players::AskedOfAll,
    /// Who is Player 1, as the player chose it while Nightjar runs.
    order: nightjar_policy::controller::player_order::PlayerOrder,
    rumble_feel: nightjar_policy::rumble::RumbleFeel,
    /// How long Guide is held to open the stream menu; None: Guide always goes to the PC.
    guide_hold: Option<std::time::Duration>,
    /// Split Screen routes the other side straight to its gamepads, outside the wheel.
    parked: bool,
    /// "Keep Steam buttons on this device": Steam and Quick Access stay with Game Mode, even with
    /// direct HID forced ([`local_steam_buttons_for`]).
    #[cfg(target_os = "linux")]
    local_steam_buttons: bool,
    /// "Back button as Guide" (never with `back_opens_menu`, [`PadSettings`]).
    back_as_guide: bool,
    /// The settings' dead zones, for a mapping without its own.
    dead_zones: DeadZones,
    /// "Controllers" One player: every controller is sent as gamepad 0 ([`one_player`]).
    one_player: bool,
    /// Active stream's emulated controller type override (`LI_CTYPE_*` or `CTYPE_UNKNOWN` when
    /// `auto`), resolved from `Settings::emulated_controller`. Non-zero overrides per-controller
    /// `Mapping::connect_as` for this stream.
    forced_ctype: u8,
    /// The gamepad slots this stream's host takes ([`InputQueue::max_controllers`]), set when a
    /// stream starts. None before one, which takes every slot.
    limit: Option<u8>,
    /// A reconnect is still the same game, even during the gap between sessions.
    keeping_players: bool,
    /// The stream's one notice for controllers past [`Self::limit`] has been shown.
    refused_notice_shown: bool,
    /// Controllers left closed while they are forwarded over USB to the host, with what matched
    /// them ([`crate::usb_arbitration`]); reopened once the forwarding stops.
    paused: Vec<(SDL_JoystickID, crate::usb_arbitration::PadIdentity)>,
    /// The devices being forwarded, and the generation of them last applied.
    arbitration: crate::usb_arbitration::Registry,
    arbitrated: u64,
    /// When each open pad was opened, as a generation of `arbitration`.
    opened_at: Vec<(SDL_JoystickID, u64)>,
    /// Controllers whose Bluetooth audio stopped this stream ([`Self::reap_bt_audio`]): not
    /// opened again until they reconnect (a new instance id) or the next stream starts.
    bt_audio_failed: Vec<SDL_JoystickID>,
    /// Direct HID driver for the Steam Controller (2026) over USB, Bluetooth and wireless receivers.
    sc26: crate::steam_controller_2026::Sc26Manager,
    /// When `true` (`settings.controllers == false`), SC26 HID is never opened so Lizard Mode
    /// stays untouched.
    sc26_disabled: bool,
    /// "Read Steam Controller (2026) directly" as last applied; None before the first
    /// [`Self::configure`], which finds SDL set up for it.
    sc26_direct: Option<SteamControllerDirect>,
    /// Force a scan on the next poll, where a duplicate Steam virtual pad can be released.
    sc26_rescan: bool,
    #[cfg(target_os = "macos")]
    apple_puck: apple_puck::State,
    /// Split screen's other side reads the Steam Controllers (2026): every set of controllers
    /// opens all of them, and two would play them on both PCs.
    sc26_elsewhere: bool,
    /// Synthetic SDL gamepad events emitted from physical SC26 button/stick/trigger transitions
    /// (and unplugs) for Launcher, Control Center, and Launch Curtain routing.
    sc26_events: Vec<SDL_Event>,
    /// Quick wheel capture for the next live HID poll.
    sc26_radial: WheelCapture,
    /// The last poll's Steam Controller reports were the stream's.
    sc26_live: bool,
    /// Steam, another window or Nightjar's menu had the controllers since the last live poll.
    sc26_away: bool,
    /// Local menu pointer deltas and pad clicks produced by physical SC26 trackpads outside live
    /// stream input (`nightjar#418`).
    sc26_pointer_events: Vec<crate::steam_controller_2026::Sc26PointerEvent>,
    /// Window-space cursor position tracked across physical mouse motion and SC26 trackpads.
    sc26_menu_cursor: crate::steam_controller_2026::Sc26MenuCursor,
    /// Backoff state for failed Steam Deck `hidraw` IMU probes so repeated `assign_slots()` calls
    /// never rescan `/sys/class/hidraw` or stall in `/dev/hidraw*` `poll()`.
    deck_imu_probe: steam_deck_imu::DeckImuProbeBackoff,
    deck_search: Option<steam_deck_imu::DeckSearch>,
    /// Last live-sending state reported to direct Steam Deck hidraw readers so on-demand attaches
    /// inherit it immediately instead of waiting a frame.
    deck_imu_sending: bool,
    #[cfg(test)]
    assign_slots_calls: usize,
    /// The lines logged for controllers and joysticks that connected ([`arrival`]).
    #[cfg(test)]
    arrivals: Vec<String>,
    /// Windows only: `SDL_INIT_GAMEPAD` temporarily shut down while a USB forwarding open/import
    /// runs so SDL HIDAPI/DirectInput handles cannot block `usbipd-win` (`#213`), alongside
    /// bystander pads to restore silently once opening finishes.
    #[cfg(windows)]
    sdl_suspended: bool,
    #[cfg(windows)]
    suspended_pads: Vec<arbitration::SuspendedPad>,
}

/// Whether Back held over `held` may still complete the Control Center combo `combo` (0: none), so
/// it waits for the combo's last button as it does for a quit combo with Select.
pub(crate) fn waits_for(held: u32, combo: u32) -> bool {
    combo != 0 && held & !combo == 0
}

/// Environment override of Settings > Controller > "Read Steam Controller (2026) directly": `=1`
/// forces direct SC26 raw-HID claiming inside Gamescope or Steam, `=0` disables it anywhere
/// (`nightjar#236`, `nightjar#298`).
pub const SC26_HID_ENV: &str = "NIGHTJAR_SC26_HID";

/// Whether the Steam and Quick Access buttons stay on this device: the environment's `1` or `0`,
/// else the player's setting.
#[cfg(target_os = "linux")]
pub(crate) fn local_steam_buttons_for(env_value: Option<&str>, setting: bool) -> bool {
    match env_value.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => setting,
    }
}

/// Pure check for Steam-launch environment variables indicating that local Steam Input owns
/// connected controllers (`SteamAppId`, `SteamGameId`, or `ENABLE_STEAM_INPUT`).
pub(crate) fn launched_in_steam_for(
    steam_app_id: Option<&str>,
    steam_game_id: Option<&str>,
    enable_steam_input: Option<&str>,
) -> bool {
    let active = |v: Option<&str>| v.map(str::trim).is_some_and(|s| !s.is_empty() && s != "0");
    active(steam_app_id) || active(steam_game_id) || active(enable_steam_input)
}

/// Whether Steam started Nightjar, which then gets Steam's virtual controller.
pub fn launched_in_steam() -> bool {
    launched_in_steam_for(
        std::env::var("SteamAppId").ok().as_deref(),
        std::env::var("SteamGameId").ok().as_deref(),
        std::env::var("ENABLE_STEAM_INPUT").ok().as_deref(),
    )
}

/// Pure decision for whether Nightjar may claim a physical Steam Controller (2026) directly via
/// `SDL_hid_*` / hidraw. Inside Gamescope (SteamOS / Bazzite Gaming Mode) or when launched from
/// Steam (`SteamAppId` / `SteamGameId` / `ENABLE_STEAM_INPUT`), local Steam Input already owns the
/// physical controller and translates it into gamepad/mouse/overlay events; opening raw HID
/// alongside Steam Input causes double inputs and bypasses the Steam Overlay (`nightjar#236`,
/// `nightjar#298`). The environment wins over the player's `setting`.
pub(crate) fn sc26_direct_hid_allowed_for(
    gamescope: bool,
    in_steam: bool,
    env_value: Option<&str>,
    setting: SteamControllerDirect,
) -> bool {
    match (env_value.map(str::trim), setting) {
        (Some("1"), _) => true,
        (Some("0"), _) => false,
        (_, SteamControllerDirect::On) => true,
        (_, SteamControllerDirect::Off) => false,
        (_, SteamControllerDirect::Automatic) => !gamescope && !in_steam,
    }
}

pub(crate) fn sc26_direct_hid_allowed(setting: SteamControllerDirect) -> bool {
    #[cfg(target_os = "linux")]
    let gamescope = crate::handheld::gamescope();
    #[cfg(not(target_os = "linux"))]
    let gamescope = false;
    sc26_direct_hid_allowed_for(
        gamescope,
        launched_in_steam(),
        std::env::var(SC26_HID_ENV).ok().as_deref(),
        setting,
    )
}

/// Pure decision for whether Nightjar should disable SDL's Steam HIDAPI drivers (`SDL_HIDAPI_DriverSteam`
/// and `SDL_HIDAPI_DriverSteamTriton`) via `SDL_HINT_JOYSTICK_HIDAPI_STEAM=0`.
///
/// Unlike legacy Steam Controller 1 (`SDL_hidapi_steam.c`), SDL3's `SDL_hidapi_steam_triton.c` enables
/// itself whenever `SDL_HINT_JOYSTICK_HIDAPI` is on:
/// - When [`sc26_direct_hid_allowed`] is true, Nightjar owns SC26 directly via `Sc26Manager`; disabling
///   SDL's Steam HIDAPI driver stops SDL from opening `/dev/hidraw*` and clearing Lizard Mode itself.
/// - When Steam Input / Gamescope is active (unless the user explicitly disabled `Steam Virtual Gamepad`
///   via `SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD=0`), disabling SDL's Steam HIDAPI driver stops
///   SDL from opening a second `Pad` alongside `Steam Virtual Gamepad` and causing double menu input
///   (`nightjar#298`).
pub(crate) fn should_disable_sdl_steam_hidapi_for(
    direct_allowed: bool,
    gamescope: bool,
    in_steam: bool,
    env_hidapi_steam: Option<&str>,
    env_allow_virtual: Option<&str>,
) -> bool {
    if env_hidapi_steam.is_some_and(|v| !v.trim().is_empty()) {
        return false;
    }
    let allow_virtual = !matches!(env_allow_virtual.map(str::trim), Some("0"));
    direct_allowed || ((gamescope || in_steam) && allow_virtual)
}

/// Returns whether Nightjar should set `SDL_HINT_JOYSTICK_HIDAPI_STEAM=0` before `SDL_Init`.
pub fn should_disable_sdl_steam_hidapi(setting: SteamControllerDirect) -> bool {
    #[cfg(target_os = "linux")]
    let gamescope = crate::handheld::gamescope();
    #[cfg(not(target_os = "linux"))]
    let gamescope = false;
    let direct_allowed = sc26_direct_hid_allowed(setting);
    let in_steam = launched_in_steam();
    let env_hidapi_steam = std::env::var("SDL_JOYSTICK_HIDAPI_STEAM").ok();
    let env_allow_virtual = std::env::var("SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD").ok();
    should_disable_sdl_steam_hidapi_for(
        direct_allowed,
        gamescope,
        in_steam,
        env_hidapi_steam.as_deref(),
        env_allow_virtual.as_deref(),
    )
}

/// Returns whether `(vid, pid)` is Steam Input's virtual gamepad (`28de:11ff`).
pub(crate) fn is_steam_virtual_gamepad(vid: u16, pid: u16) -> bool {
    vid == steam_deck_imu::VALVE_VENDOR_ID
        && pid == steam_deck_imu::STEAM_VIRTUAL_GAMEPAD_PRODUCT_ID
}

/// Returns whether an SDL joystick GUID's underlying `(vid, pid, version)` identifies Steam
/// Input's virtual gamepad (`28de:11ff`, or Xbox 360 v0 on macOS). Unlike
/// `SDL_GetGamepadVendorForID` / `SDL_GetGamepadProductForID`, SDL's GUID retains `28de:11ff`
/// even when Steam's `virtualgamepadinfo.txt` substitutes the physical controller's VID/PID
/// (`nightjar#298`).
pub(crate) fn is_steam_virtual_gamepad_guid_info(
    vid: u16,
    pid: u16,
    version: u16,
    is_macos: bool,
) -> bool {
    is_steam_virtual_gamepad(vid, pid)
        || (is_macos && vid == 0x045e && pid == 0x028e && version == 0)
}

fn is_steam_virtual_gamepad_id(id: SDL_JoystickID) -> bool {
    let (mut vid, mut pid, mut version) = (0u16, 0u16, 0u16);
    // SAFETY: read-only SDL query by joystick instance id before or during open.
    unsafe {
        let guid = SDL_GetGamepadGUIDForID(id);
        SDL_GetJoystickGUIDInfo(guid, &mut vid, &mut pid, &mut version, std::ptr::null_mut());
    }
    is_steam_virtual_gamepad_guid_info(vid, pid, version, cfg!(target_os = "macos"))
}

/// Windows: checks whether a local Steam client process is currently running on this PC by
/// reading `HKCU\Software\Valve\Steam\ActiveProcess\pid` and confirming that PID is alive
/// (`nightjar#298`).
#[cfg(target_os = "windows")]
pub fn local_steam_running() -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, STILL_ACTIVE};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::core::w;

    let mut pid = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: constant NUL-terminated wide strings; `pid` and `size` are valid stack locals.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam\ActiveProcess"),
            w!("pid"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut pid).cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || size != std::mem::size_of::<u32>() as u32 || pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` returns an owned process handle closed unconditionally below.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut code = 0u32;
    // SAFETY: `handle` is open and `code` is a valid out pointer.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) }.is_ok();
    // SAFETY: `handle` is open and closed once here.
    let _ = unsafe { CloseHandle(handle) };
    ok && code == STILL_ACTIVE.0 as u32
}

/// Follow Moonlight iOS/tvOS's extended-gamepad rule (Cameron Gutman, GPL-3.0,
/// ControllerSupport.isSupportedGamepad, see NOTICE). SDL exposes a shoulder button for
/// extended gamepads and none for the Siri Remote. The device name, category and vendor
/// ID cannot reliably distinguish the remote from other controllers on tvOS.
fn is_micro_gamepad(id: SDL_JoystickID) -> bool {
    // SAFETY: a read-only SDL query by instance id; the mapping string is SDL's to free.
    unsafe {
        let mapping = SDL_GetGamepadMappingForID(id);
        if mapping.is_null() {
            return false;
        }
        let shoulders = std::ffi::CStr::from_ptr(mapping)
            .to_string_lossy()
            .contains("leftshoulder:");
        SDL_free(mapping.cast());
        !shoulders
    }
}

impl Gamepads {
    /// Registers an optional wakeup callback fired when the SC26 worker pushes events into an
    /// empty outbox (and immediately if events are already queued).
    pub fn set_sc26_waker(&mut self, waker: Option<std::sync::Arc<dyn Fn() + Send + Sync>>) {
        self.sc26.set_waker(waker);
    }

    /// Snapshot for `nightjar-desktop-ui` without exposing `sdl3-sys`.
    pub fn view(&self) -> PadsView {
        let mut pads: Vec<PadEntry> = self
            .pads
            .iter()
            .map(|pad| {
                let raw = pad.raw_physical();
                PadEntry {
                    id: pad.id.0,
                    index: pad.index,
                    key: pad.key.clone(),
                    name: pad.name.clone(),
                    brand: pad.brand(),
                    read_raw: Some(std::sync::Arc::new(move || raw)),
                }
            })
            .collect();
        pads.extend(self.sc26.pad_entries());
        PadsView {
            stream_players: None,
            pads,
            mappings: self.mappings.clone(),
            swap_face_buttons: self.swap_face_buttons,
            feedback_routes: Default::default(),
        }
    }

    /// Leaves the Steam Controllers (2026) to split screen's other side, or takes them back, from
    /// the next [`Self::configure`] on.
    pub fn leave_sc26(&mut self, elsewhere: bool) {
        self.sc26_elsewhere = elsewhere;
    }

    /// The PC's and the game's remaps, over the main mappings from here on, for the controllers
    /// connected and those that come. Set as a stream begins; empty when it is over, so none of
    /// them reaches the launcher or the next game.
    pub fn set_layers(&mut self, layers: MappingLayers) {
        if self.layers == layers {
            return;
        }
        self.layers = layers;
        for pad in &mut self.pads {
            pad.mapping = self.layers.resolve(&pad.key, self.mappings.get(&pad.key));
        }
        self.refresh_sc26_mappings();
        // The Steam Deck's own reader has a copy of the mapping, and may be needed only now.
        self.deck_imu_probe.reset();
        self.refresh_deck_imu();
    }

    /// A set of controllers for split screen's second side, none in it yet and without remaps of its
    /// own until its stream begins. This set keeps the Steam Controllers (2026). The sides change
    /// places, so the new set can be the app's own once split screen is over: it gets the waker that
    /// lets those controllers wake the launcher too.
    pub fn for_second_side(&self, settings: &crate::config::Settings) -> Self {
        let mut pads = Self {
            parked: true,
            mappings: self.mappings.clone(),
            order: self.order.clone(),
            #[cfg(target_os = "macos")]
            apple_puck: self.apple_puck.for_second_side(),
            ..Self::default()
        };
        pads.sc26.set_order(self.order.clone());
        pads.set_sc26_waker(self.sc26.waker());
        pads.leave_sc26(true);
        pads.configure(settings);
        pads
    }

    /// Split screen is over: every controller of `others`, the other side's set, comes to this one
    /// through `plug_in` ([`Self::added`], or a stream that tells its PC too), and this one reads
    /// the Steam Controllers (2026) from the next [`Self::configure`] on, whichever side it played.
    pub fn take_back(
        &mut self,
        mut others: Self,
        mut plug_in: impl FnMut(&mut Self, SDL_JoystickID),
    ) {
        for id in others.pads.iter().map(|p| p.id).collect::<Vec<_>>() {
            others.removed(id);
            plug_in(self, id);
        }
        #[cfg(windows)]
        {
            for mut sp in others.suspended_pads.drain(..) {
                sp.reset_stream_state();
                self.suspended_pads.push(sp);
            }
            self.paused.append(&mut others.paused);
            self.sdl_suspended |= others.sdl_suspended;
        }
        #[cfg(target_os = "macos")]
        for id in std::mem::take(&mut others.apple_puck.held) {
            self.hold_apple_puck(id);
        }
        self.parked = false;
        self.leave_sc26(false);
    }

    pub fn configure(&mut self, settings: &crate::config::Settings) {
        let direct_before = self
            .sc26_direct
            .replace(settings.steam_controller_direct)
            .map(sc26_direct_hid_allowed);
        let direct_allowed = self.sc26_direct_allowed();
        if !direct_allowed && settings.controllers {
            static LOGGED: std::sync::Once = std::sync::Once::new();
            LOGGED.call_once(|| {
                eprintln!(
                    "nightjar: Steam Controller direct HID skipped (Settings > Controller > Read Steam Controller (2026) directly, or {SC26_HID_ENV}, decides; Automatic leaves it to Steam Input)"
                );
            });
        }
        #[cfg(target_os = "linux")]
        {
            self.local_steam_buttons = local_steam_buttons_for(
                std::env::var("NIGHTJAR_LOCAL_STEAM_BUTTONS")
                    .ok()
                    .as_deref(),
                settings.local_steam_buttons,
            );
        }
        self.sc26_disabled = !settings.controllers || !direct_allowed || self.sc26_elsewhere;
        if self.sc26_disabled {
            self.sc26.close_all();
            #[cfg(target_os = "macos")]
            self.release_direct_puck();
            self.sc26_events.clear();
            self.sc26_pointer_events.clear();
        }
        self.swap_face_buttons = settings.swap_face_buttons;
        self.motion = settings.controller_motion;
        self.device_motion = device_motion(settings);
        self.back_opens_menu = settings.back_opens_menu;
        self.quit_combo = settings.gamepad_quit_combo;
        self.menu_combo = settings.gamepad_menu_combo;
        self.menu_buttons.clone_from(&settings.stream_menu_buttons);
        self.set_button_combos(
            nightjar_policy::controller::pad_combo::PadCombos::parse_lenient(
                &settings.controller_button_combos,
            )
            .rules(),
        );
        self.mouse_emulation = settings.controller_mouse;
        self.analog_scrolling = settings.analog_scrolling;
        self.mouse_fixed_step = settings.mouse_fixed_step;
        self.mouse_emulation_sensitivity = settings.mouse_emulation_sensitivity;
        self.touchpad_as_mouse = settings.gamepad_touchpad_as_mouse;
        self.rumble_feel = settings.rumble_feel;
        let pad_settings = PadSettings::from(settings);
        (self.back_as_guide, self.dead_zones) =
            (pad_settings.back_as_guide, pad_settings.dead_zones);
        self.one_player = one_player(settings);
        let (_, forced_ctype) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        self.forced_ctype = forced_ctype;
        self.sc26.set_forced_ctype(forced_ctype);
        self.assign_slots();
        self.configure_guide(settings);
        if direct_before.is_some_and(|before| before != direct_allowed) {
            self.sc26_direct_changed(direct_allowed);
        }
    }

    /// Whether Nightjar may read a Steam Controller (2026) itself, by the settings last applied.
    pub(crate) fn sc26_direct_allowed(&self) -> bool {
        sc26_direct_hid_allowed(self.sc26_direct.unwrap_or_default())
    }

    /// The player switched direct reading while Nightjar runs: SDL's own Steam driver gets or gives
    /// up the controller as at a start, and the gamepads that stand for it close or open, as SDL
    /// announces a connected one only once.
    fn sc26_direct_changed(&mut self, allowed: bool) {
        let setting = self.sc26_direct.unwrap_or_default();
        if should_disable_sdl_steam_hidapi(setting) {
            crate::sdl::set_hint(SDL_HINT_JOYSTICK_HIDAPI_STEAM, c"0");
        } else {
            // SAFETY: a static hint name; back to SDL's default or the user's own variable.
            unsafe { SDL_ResetHint(SDL_HINT_JOYSTICK_HIDAPI_STEAM) };
        }
        let is_sc26 = |(vid, pid): (u16, u16)| nightjar_policy::sc26_hid::is_sc26(vid, pid);
        if allowed {
            // A Steam virtual gamepad stays until the controller itself is linked.
            let read_twice: Vec<SDL_JoystickID> = (self.pads.iter())
                .filter(|pad| !pad.is_steam_virtual() && is_sc26(pad.usb_id))
                .map(|pad| pad.id)
                .collect();
            for id in read_twice {
                self.removed(id);
            }
            self.sc26_rescan = true;
            return;
        }
        // SAFETY: SDL allocates the list, which is copied and freed here.
        let connected: Vec<SDL_JoystickID> = unsafe {
            let mut count = 0i32;
            let list = SDL_GetGamepads(&mut count);
            if list.is_null() {
                return;
            }
            let ids = std::slice::from_raw_parts(list, count.max(0) as usize).to_vec();
            SDL_free(list.cast());
            ids
        };
        for id in connected {
            // SAFETY: read-only SDL query by joystick instance id.
            let usb_id = unsafe {
                (
                    SDL_GetGamepadVendorForID(id),
                    SDL_GetGamepadProductForID(id),
                )
            };
            if is_sc26(usb_id) || is_steam_virtual_gamepad_id(id) {
                // `added` logs a failure and knows the ones already open.
                let _ = self.added(id);
            }
        }
    }

    /// The presenting side has the quick wheel. The other keeps Hold Guide
    /// for its Control Center, even when the wheel took over that shortcut.
    pub fn set_split_parked(&mut self, parked: bool, settings: &crate::config::Settings) {
        self.parked = parked;
        if parked {
            self.set_sc26_radial_button(None, None);
        }
        self.configure_guide(settings);
    }

    fn configure_guide(&mut self, settings: &crate::config::Settings) {
        use nightjar_policy::radial_wheel::{HOLD_DELAY_MS, suppresses_guide_menu_hold};
        let wheel = suppresses_guide_menu_hold(
            settings.gamepad_radial_wheel,
            settings.gamepad_radial_wheel_button,
        );
        self.guide_hold = match (wheel, self.parked, settings.guide_hold_ms) {
            (true, false, _) | (false, _, 0) => None,
            (true, true, 0) => Some(std::time::Duration::from_millis(HOLD_DELAY_MS)),
            (_, _, ms) => Some(std::time::Duration::from_millis(ms.into())),
        };
        if self.guide_hold.is_none() {
            // Turned off mid-press: the held Guide is forgotten (the PC never had it), a tap still goes up on the tick.
            for pad in &mut self.pads {
                if matches!(pad.guide, Guide::Held(_) | Guide::Opened) {
                    pad.guide = Guide::Up;
                }
            }
            for sc in self.sc26.controllers_mut() {
                if matches!(sc.chord.guide, Guide::Held(_) | Guide::Opened) {
                    sc.chord.guide = Guide::Up;
                }
            }
        }
    }

    /// True while at least one physical SC26 HID controller is currently linked and active.
    pub fn has_sc26(&self) -> bool {
        self.sc26.count() > 0
    }

    /// Whether host feedback (haptic PCM and adaptive triggers) may reach the controllers now.
    pub(crate) fn set_feedback_allowed(&self, allowed: bool) {
        if allowed {
            if self.feedback_suppressed.replace(false) {
                self.replay_trigger_effects();
            }
        } else if !self.feedback_suppressed.get() {
            // The other side can open the split-screen selector without this
            // side opening a menu. Release persistent effects on either path.
            self.stop_rumble();
        }
    }

    /// True while direct SC26 HID owns a linked physical Steam Controller and must suppress
    /// duplicate Steam Virtual Gamepad (`28de:11ff`) handles from local Steam Input.
    pub(crate) fn suppresses_steam_virtual_gamepad(&self) -> bool {
        !self.sc26_disabled && (self.has_sc26() || self.sc26.launch_mask() != 0)
    }

    /// Human-readable names of every connected controller (SDL gamepads and linked physical SC26).
    pub fn connected_names<'a>(&'a self) -> Vec<&'a str> {
        let mut names: Vec<&'a str> = self.pads.iter().map(|pad| pad.name.as_str()).collect();
        for name in self.sc26.connected_names() {
            names.push(name);
        }
        names
    }

    /// Whether one of them is Steam Input's virtual gamepad.
    pub fn has_steam_virtual(&self) -> bool {
        self.pads.iter().any(Pad::is_steam_virtual)
    }

    /// What is left of a controller's battery, in percent: the first player's whose controller says so.
    pub fn battery_percent(&self) -> Option<u8> {
        let left = |pad: &Pad| {
            let mut percent = -1;
            // SAFETY: the pad is open, and SDL only writes the number.
            let state = unsafe { SDL_GetGamepadPowerInfo(pad.handle, &mut percent) };
            Some((pad.index, battery_left(state, percent)?))
        };
        let pads = self.pads.iter().filter(|pad| !pad.refused);
        Some(pads.filter_map(left).min_by_key(|(index, _)| *index)?.1)
    }

    /// Total number of connected controllers (SDL gamepads and linked physical SC26).
    pub fn connected_count(&self) -> usize {
        self.pads.len() + self.sc26.count()
    }

    /// Drains queued synthetic SDL events produced by physical SC26 transitions since the last call.
    pub fn take_sc26_events(&mut self) -> Vec<SDL_Event> {
        std::mem::take(&mut self.sc26_events)
    }

    /// Drains queued local menu pointer deltas and pad-click transitions produced by physical SC26
    /// trackpads outside live stream input (`nightjar#418`).
    pub fn take_sc26_pointer_events(
        &mut self,
    ) -> Vec<crate::steam_controller_2026::Sc26PointerEvent> {
        std::mem::take(&mut self.sc26_pointer_events)
    }

    /// Synchronizes the SC26 launcher cursor to physical mouse motion (ignoring self-triggered warps).
    pub fn sync_sc26_menu_cursor(&mut self, x: f32, y: f32) {
        self.sc26_menu_cursor.sync(x, y);
    }

    /// Translates one [`crate::steam_controller_2026::Sc26PointerEvent`] into a clamped window-space
    /// mouse motion or button action for Nightjar's launcher menus.
    pub fn apply_sc26_menu_pointer(
        &mut self,
        event: crate::steam_controller_2026::Sc26PointerEvent,
        window_size: (f32, f32),
        seed_mouse: Option<(f32, f32)>,
    ) -> Option<crate::steam_controller_2026::Sc26MenuMouseAction> {
        self.sc26_menu_cursor.apply(event, window_size, seed_mouse)
    }

    /// Queries held button/axis state for a synthetic SC26 joystick ID (for `nav_repeat`);
    /// returns `None` when `pad_id` is not an open SC26 so the caller falls through to SDL.
    pub fn sc26_nav_held(
        &self,
        pad_id: u32,
        button: Option<u8>,
        axis: Option<(u8, bool)>,
    ) -> Option<bool> {
        let id = SDL_JoystickID(pad_id);
        if let Some(btn) = button {
            return self.sc26.nav_button_held(id, btn);
        }
        if let Some((ax, positive)) = axis {
            let value = i32::from(self.sc26.nav_axis_value(id, ax)?);
            return Some(if positive {
                value > 12000
            } else {
                value < -12000
            });
        }
        None
    }

    /// Opens a newly attached gamepad and logs it. One that SDL cannot open, or one past the
    /// [`MAX_PADS`] the host takes, is logged and left out, and the caller tells the user.
    pub fn added(&mut self, id: SDL_JoystickID) -> Result<(), NotOpened> {
        if self.pads.iter().any(|p| p.id == id) || self.skip_output(id) {
            return Ok(());
        }
        // SAFETY: read-only SDL query by joystick instance id before opening.
        let (pre_vid, pre_pid) = unsafe {
            (
                SDL_GetGamepadVendorForID(id),
                SDL_GetGamepadProductForID(id),
            )
        };
        let steam_virtual =
            is_steam_virtual_gamepad(pre_vid, pre_pid) || is_steam_virtual_gamepad_id(id);
        if !steam_virtual
            && nightjar_policy::sc26_hid::is_sc26(pre_vid, pre_pid)
            && self.sc26_direct_allowed()
        {
            // Claimed directly by the SC26 HID driver so SDL does not open a duplicate handle.
            // Keep Lizard Mode untouched when controllers are disabled.
            if !self.sc26_disabled {
                #[cfg(target_os = "macos")]
                if self.pads.iter().any(|pad| pad.apple_puck) {
                    self.sc26_rescan = true;
                    return Ok(());
                }
                if self.pads.iter().any(|pad| pad.is_steam_virtual()) {
                    // Only the poll and pre-launch paths can evict the virtual pad before
                    // assigning slots. Scanning here would leave a lone controller on player 2.
                    self.sc26_rescan = true;
                    return Ok(());
                }
                let used: Vec<u8> = self.pads.iter().map(|p| p.index).collect();
                let _ = self.sc26.scan(
                    &self.arbitration,
                    &used,
                    self.one_player,
                    self.controller_limit(),
                    true,
                );
                self.assign_slots();
            }
            return Ok(());
        }
        if steam_virtual && self.suppresses_steam_virtual_gamepad() {
            eprintln!(
                "nightjar: controller {}: ignoring Steam Virtual Gamepad (28de:11ff) while physical Steam Controller HID is active",
                id.0
            );
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        let apple_puck = Self::is_apple_puck_id(id);
        #[cfg(target_os = "macos")]
        if apple_puck && self.direct_puck_linked() {
            eprintln!(
                "nightjar: controller {}: ignoring Apple's copy of the Steam Controller Puck, which Nightjar reads itself",
                id.0
            );
            self.hold_apple_puck(id);
            return Ok(());
        }
        let mut used: Vec<u8> = self.pads.iter().map(|p| p.index).collect();
        used.extend(self.sc26.used_indices());
        if self.forwarded_here(id) {
            return Ok(());
        }
        if cfg!(target_os = "tvos") && is_micro_gamepad(id) {
            eprintln!(
                "nightjar: controller {}: a micro gamepad (the Siri Remote), not a controller for the PC",
                id.0
            );
            return Ok(());
        }
        let Some(mut index) = (0..MAX_PADS as u8).find(|i| !used.contains(i)) else {
            eprintln!(
                "nightjar: controller {}: left out, {MAX_PADS} are already connected",
                id.0
            );
            return Err(NotOpened::Limit);
        };
        // SAFETY: opening a gamepad SDL reported.
        let handle = unsafe { SDL_OpenGamepad(id) };
        if handle.is_null() {
            let error = crate::sdl::error();
            eprintln!(
                "nightjar: controller {}: could not be opened: {error}",
                id.0
            );
            return Err(NotOpened::Failed(error));
        }
        if !steam_virtual && self.skip_serial(id, handle) {
            // SAFETY: this new reference has not been handed to a Pad.
            unsafe { SDL_CloseGamepad(handle) };
            return Ok(());
        }
        let sdl_name = unsafe {
            let name = SDL_GetGamepadName(handle);
            (!name.is_null()).then(|| {
                std::ffi::CStr::from_ptr(name)
                    .to_string_lossy()
                    .into_owned()
            })
        };
        let (vendor, product) =
            unsafe { (SDL_GetGamepadVendor(handle), SDL_GetGamepadProduct(handle)) };
        // A nameless pad's mapping is keyed in English, so it does not follow the language.
        const UNNAMED: &str = en("Controller");
        let key = if vendor != 0 || product != 0 {
            format!("usb:{vendor:04x}:{product:04x}")
        } else {
            format!("name:{}", sdl_name.as_deref().unwrap_or(UNNAMED))
        };
        let name = sdl_name.unwrap_or_else(|| crate::strings::tr(UNNAMED).to_owned());
        let mapping = self.layers.resolve(&key, self.mappings.get(&key));
        let who = players::who(handle, &key);
        let seat = self.seat_of(&who, &used);
        index = seat.unwrap_or(index);
        // SAFETY: the gamepad opened above; read-only queries.
        let has_touchpad_click = unsafe {
            matches!(
                SDL_GetGamepadType(handle),
                SDL_GAMEPAD_TYPE_PS3 | SDL_GAMEPAD_TYPE_PS4 | SDL_GAMEPAD_TYPE_PS5
            ) || SDL_GamepadHasButton(handle, SDL_GAMEPAD_BUTTON_TOUCHPAD)
        };
        self.pads.push(Pad {
            audio: None,
            bt_audio: None,
            id,
            handle,
            index,
            sent_as: sent_index(self.one_player, index),
            who,
            key,
            name,
            mapping,
            raw_buttons: 0,
            deck_extra_sdl: 0,
            raw_axes: [0; 6],
            triggers_elsewhere: Default::default(),
            usb_id: (vendor, product),
            steam_virtual,
            #[cfg(target_os = "macos")]
            apple_puck,
            c_down: false,
            mouse: crate::controller_mouse::Mouse::default(),
            touchpad: crate::controller_mouse::Touchpad::default(),
            buttons: 0,
            lt: 0,
            rt: 0,
            ls: (0, 0),
            rs: (0, 0),
            motion_rates: Default::default(),
            game_light: Default::default(),
            announced: false,
            refused: false,
            has_touchpad_click,
            clickpad_swallowed: 0,
            back_waiting: false,
            guide: Guide::Up,
            guide_bit: 1 << SDL_GAMEPAD_BUTTON_GUIDE.0,
            shortcut_gate: None,
            combo_gate: None,
            touchpad_contacts: Vec::new(),
            deck_imu: None,
            rumble_failed: false,
            #[cfg(windows)]
            trigger_motors: trigger_motors::TriggerMotors::of(handle, steam_virtual),
            #[cfg(all(test, not(windows)))]
            trigger_motors: None,
        });
        self.note_connected();
        self.note_opened(id);
        self.assign_slots();
        if seat.is_some()
            && let Some(number) = (self.pads.iter().find(|pad| pad.id == id)).and_then(Pad::slot)
        {
            self.light_up(number);
        }
        Ok(())
    }

    /// Closes a removed gamepad; returns the gamepad number the PC knew it as, or None when the
    /// host had no slot for it. A controller the host had refused takes the slot it leaves
    /// ([`Self::assign_slots`]).
    pub fn removed(&mut self, id: SDL_JoystickID) -> Option<u8> {
        self.removed_with(id, None)
    }

    /// Closes a removed gamepad during a stream, releasing any simulated mouse buttons and
    /// cancelling active DualSense/DualShock touchpad contacts on `queue` before dropping `Pad`
    /// (including in `OnePlayer` mode where `active_mask` keeps slot 0 active).
    ///
    /// Callers holding a live `Session::input` lock must call [`Self::release_mouse`] inside the
    /// lock and [`Self::removed`] outside it so joining the Steam Deck IMU worker cannot deadlock
    /// on the input queue mutex.
    pub fn removed_with(
        &mut self,
        id: SDL_JoystickID,
        queue: Option<&mut InputQueue>,
    ) -> Option<u8> {
        #[cfg(target_os = "macos")]
        self.apple_puck.held.retain(|held| *held != id);
        self.local_outputs.retain(|held| *held != id);
        #[cfg(windows)]
        self.output_checks.forget(id);
        self.paused.retain(|(paused, _)| *paused != id);
        self.opened_at.retain(|(opened, _)| *opened != id);
        self.bt_audio_failed.retain(|failed| *failed != id);
        let position = self.pads.iter().position(|p| p.id == id)?;
        let mut pad = self.pads.remove(position);
        let forced_ctype = self.forced_ctype;
        if let Some(queue) = queue {
            pad.mouse.release(queue);
            pad.touchpad.release(queue);
            pad.cancel_touchpad_contacts_for(forced_ctype, queue);
        }
        let slot = pad.slot();
        if let Some(audio) = &pad.audio {
            audio.reset(pad.handle);
        }
        drop(pad.audio);
        pad.deck_imu = None;
        // SAFETY: a gamepad we opened.
        unsafe { SDL_CloseGamepad(pad.handle) };
        // The game's trigger effects were for this controller, not for the one that takes its number.
        if let Some(slot) = slot
            && !self.pads.iter().any(|pad| pad.slot() == Some(slot))
        {
            self.trigger_memory.borrow_mut().forget(slot);
            self.remember(slot.into(), |asked| *asked = Default::default());
        }
        #[cfg(target_os = "macos")]
        if self.apple_puck.removing_duplicates {
            return slot;
        }
        self.assign_slots();
        slot
    }

    /// Clears local chord and Guide-hold state accumulated while the Launch Curtain suppressed
    /// host input so buttons or Guide held across curtain lift never leak to the PC.
    pub fn clear_curtain_state(&mut self) {
        for pad in &mut self.pads {
            pad.raw_buttons = 0;
            pad.deck_extra_sdl = 0;
            pad.back_waiting = false;
            pad.shortcut_gate = None;
            pad.combo_gate = None;
            if matches!(pad.guide, Guide::Held(_)) {
                pad.guide = Guide::Opened;
            }
        }
        for sc in self.sc26.controllers_mut() {
            sc.chord.raw_buttons = 0;
            sc.chord.back_waiting = false;
            sc.chord.pause_shortcuts();
            if matches!(sc.chord.guide, Guide::Held(_)) {
                sc.chord.guide = Guide::Opened;
            }
        }
    }

    /// True when pad `id` has no other buttons or Guide held under the Launch Curtain, so a plain
    /// `A` or `B` press acts on the curtain rather than completing a quit or menu chord.
    pub fn curtain_button_clean(&self, id: SDL_JoystickID) -> bool {
        if let Some(sc) = self.sc26.find_by_synthetic_id(id) {
            return sc.chord.raw_buttons == 0
                && !sc.chord.back_waiting
                && matches!(sc.chord.guide, Guide::Up);
        }
        self.pads
            .iter()
            .find(|p| p.id == id)
            .is_none_or(|p| p.raw_buttons == 0 && !p.back_waiting && matches!(p.guide, Guide::Up))
    }

    fn refresh_sc26_mappings(&mut self) {
        let settings = self.pad_settings();
        for sc in self.sc26.controllers_mut() {
            let key = sc.key();
            sc.mapping = self.layers.resolve(&key, self.mappings.get(&key));
            sc.settings = settings;
        }
    }

    /// The gamepad slots this host takes: [`Self::limit`], or every one before a stream.
    pub fn controller_limit(&self) -> u8 {
        self.limit.unwrap_or(MAX_PADS as u8)
    }

    /// Numbers each pad's slot for the PC: its own index, or 0 with One player, and whether the
    /// host has no slot for it. A refused pad moves into the first slot an in-limit controller
    /// leaves, so unplugging one starts a controller the host refused for the rest of the stream.
    fn assign_slots(&mut self) {
        self.refresh_sc26_mappings();
        #[cfg(test)]
        {
            self.assign_slots_calls += 1;
        }
        self.line_up();
        let limit = u16::from(self.controller_limit());
        if self.one_player {
            // Every controller is player 1: none is refused and every index stays.
            let mut sdl_taken = [false; MAX_PADS];
            for pad in &mut self.pads {
                pad.sent_as = 0;
                pad.refused = false;
                if usize::from(pad.index) < MAX_PADS {
                    sdl_taken[usize::from(pad.index)] = true;
                }
            }
            self.sc26.assign_slots(&sdl_taken, true, limit as u8);
            self.refresh_deck_imu();
            return;
        }
        // The slots in-limit controllers (both SDL pads and SC26) already hold; the rest are free
        // for any out-of-limit controller.
        let mut taken = [false; MAX_PADS];
        for pad in &self.pads {
            if u16::from(pad.index) < limit {
                taken[usize::from(pad.index)] = true;
            }
        }
        for idx in self.sc26.used_indices() {
            if u16::from(idx) < limit {
                taken[usize::from(idx)] = true;
            }
        }
        for pad in &mut self.pads {
            if u16::from(pad.index) >= limit {
                let Some(slot) = (0..usize::from(limit)).find(|&slot| !taken[slot]) else {
                    pad.refused = true;
                    pad.announced = false;
                    // Nor does it play as the PC's mouse.
                    pad.mouse = Default::default();
                    pad.touchpad = Default::default();
                    continue;
                };
                pad.index = slot as u8;
                pad.announced = false;
                taken[slot] = true;
            }
            pad.sent_as = pad.index;
            pad.refused = false;
        }
        // Pass only SDL-held slots into `sc26.assign_slots` so SC26 controllers keep their own
        // in-limit slots while still detecting any collision with SDL pads.
        let mut sdl_taken = [false; MAX_PADS];
        for pad in &self.pads {
            if !pad.refused && u16::from(pad.index) < limit {
                sdl_taken[usize::from(pad.index)] = true;
            }
        }
        self.sc26.assign_slots(&sdl_taken, false, limit as u8);
        self.refresh_deck_imu();
    }

    /// Sets the controller slots this stream's host takes at its start
    /// ([`InputQueue::max_controllers`]); returns how many pads are past them. Those still drive
    /// Nightjar's own menu, but nothing of theirs is sent, and [`Self::refused_notice`] says why
    /// once.
    pub fn set_limit(&mut self, limit: u8) -> usize {
        self.keeping_players = false;
        self.limit = Some(limit.clamp(1, MAX_PADS as u8));
        self.refused_notice_shown = false;
        self.assign_slots();
        self.pads.iter().filter(|pad| pad.refused).count() + self.sc26.refused_count()
    }

    /// The once-a-stream notice for the controllers this host has no slot for, if one is past the
    /// limit: "This PC takes 4 controllers".
    pub fn refused_notice(&mut self) -> Option<String> {
        if self.refused_notice_shown {
            return None;
        }
        let text = self.refused_text()?;
        self.refused_notice_shown = true;
        Some(text)
    }

    /// The words of [`Self::refused_notice`] while a controller is past the limit.
    pub fn refused_text(&self) -> Option<String> {
        (self.pads.iter().any(|pad| pad.refused) || self.sc26.has_refused())
            .then(|| trf("This PC takes {} controllers", &[&self.controller_limit()]))
    }

    /// The controllers the PC has during the stream, a line each in the players' order: "Player 1:
    /// Xbox Controller". With One player all are player 1.
    pub fn player_lines(&self) -> Vec<String> {
        let mut players: Vec<(u8, &str)> = self
            .pads
            .iter()
            .filter_map(|pad| Some((pad.slot()?, pad.name.as_str())))
            .chain(self.sc26.players())
            .collect();
        players.sort_by_key(|&(slot, _)| slot);
        players
            .into_iter()
            .map(|(slot, name)| crate::pads_view::player_line(Some(slot), name))
            .collect()
    }

    /// The gamepads the PC has during the stream: player 1 alone with "Controllers" One player
    /// (also without a controller, as Android keeps it for games that miss one added later), else
    /// one for each controller.
    pub fn active_mask(&self) -> u16 {
        if self.one_player {
            1
        } else {
            self.pads
                .iter()
                .filter(|p| !p.refused)
                .fold(0, |m, p| m | (1 << p.sent_as))
                | self.sc26.active_mask()
        }
    }

    /// The gamepad mask a launch with `settings` tells the PC: none with "Controllers" Off, player 1
    /// with One player, else one for each controller connected now.
    pub fn launch_mask(&self, settings: &crate::config::Settings) -> u32 {
        match Controllers::from_saved(settings.controllers, settings.multi_controller) {
            Controllers::Off => 0,
            Controllers::OnePlayer => 1,
            Controllers::PlayerEach => {
                self.pads.iter().fold(0, |m, p| m | (1 << p.index)) | self.sc26.launch_mask()
            }
        }
    }

    /// The controllers the PC knows as gamepad `index`: one, or every one with One player.
    fn sent_as(&self, index: u16) -> impl Iterator<Item = &Pad> {
        self.pads
            .iter()
            .filter(move |pad| u16::from(pad.sent_as) == index)
    }

    /// What each controller's state goes through on its way to the PC.
    fn pad_settings(&self) -> PadSettings {
        PadSettings {
            swap: self.swap_face_buttons,
            back_as_guide: self.back_as_guide && !self.back_opens_menu,
            dead_zones: self.dead_zones,
        }
    }

    /// Input path only, for the Gamescope launcher focus diagnostic.
    #[cfg(target_os = "linux")]
    pub fn launcher_pad_source(&self, id: SDL_JoystickID) -> &'static str {
        if self.sc26.has_synthetic_id(id) {
            return "direct HID";
        }
        match self.pads.iter().find(|p| p.id == id) {
            Some(pad) if pad.is_steam_virtual() => "Steam virtual gamepad",
            Some(_) => "SDL gamepad",
            None => "unknown",
        }
    }

    /// The saved keyboard shortcuts the controller combos send, each combo once.
    pub fn set_shortcuts(&mut self, shortcuts: Vec<(Combo, crate::shortcuts::Shortcut)>) {
        self.shortcuts = shortcuts;
    }

    /// The user-defined button combinations (`nightjar#471`). Empty disables combination gating.
    pub fn set_button_combos(&mut self, combos: Vec<nightjar_policy::controller::pad_combo::Rule>) {
        self.button_combos = combos;
        if self.button_combos.is_empty() {
            for pad in &mut self.pads {
                pad.combo_gate = None;
            }
            for sc in self.sc26.controllers_mut() {
                sc.chord.combo_gate = None;
            }
        }
    }

    /// Whether something of Nightjar's own is over the game: an on-screen keyboard, the Hold Start
    /// wheel, the touch layout editor. The Control Center, the launch curtain and a lost focus
    /// already keep the controllers or their local actions away.
    pub fn pause_shortcuts(&mut self, paused: bool) {
        self.shortcuts_paused = paused;
    }

    pub fn shortcuts_paused(&self) -> bool {
        self.shortcuts_paused
    }

    /// The keyboard shortcut `combo` sends.
    pub fn shortcut_of(&self, combo: Combo) -> Option<crate::shortcuts::Shortcut> {
        self.shortcuts
            .iter()
            .find(|(assigned, _)| *assigned == combo)
            .map(|(_, shortcut)| shortcut.clone())
    }

    /// The combos in use now. None while Back is Guide's or opens the menu: it is no Select then.
    fn shortcut_rules(&self, local_actions: bool) -> ShortcutRules {
        let select = !self.back_as_guide && !self.back_opens_menu;
        ShortcutRules {
            assigned: self
                .shortcuts
                .iter()
                .filter(|_| select)
                .fold(0, |mask, (combo, _)| mask | combo.bit()),
            here: local_actions && !self.shortcuts_paused,
        }
    }

    /// The type of this gamepad if it is a real pad, with a stick: SDL also calls some other devices
    /// gamepads.
    pub fn real_pad_type(&self, id: SDL_JoystickID) -> Option<SDL_GamepadType> {
        if self.sc26.has_synthetic_id(id) {
            return Some(SDL_GAMEPAD_TYPE_XBOX360);
        }
        let pad = self.pads.iter().find(|p| p.id == id)?;
        // SAFETY: the handle lives as long as its Pad.
        unsafe {
            let left_stick = SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_LEFTX)
                && SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_LEFTY);
            let right_stick = SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_RIGHTX)
                && SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_RIGHTY);
            (left_stick || right_stick).then(|| SDL_GetGamepadType(pad.handle))
        }
    }

    pub fn find(&mut self, id: SDL_JoystickID) -> Option<&mut Pad> {
        self.pads.iter_mut().find(|p| p.id == id)
    }

    /// Applies an SDL gamepad event to the host's controller state. Returns an action for
    /// the special combos.
    pub fn handle(&mut self, event: &SDL_Event, queue: &mut InputQueue) -> Option<Action> {
        self.handle_with_local_actions(event, true, queue)
    }

    /// Applies an SDL gamepad event to the host's controller state, gating local client actions
    /// (Hold-Guide, Back-as-menu, Quit/Menu chords, and Start-hold controller-mouse toggle) on
    /// `local_actions` (whether the Nightjar window currently owns input focus).
    pub fn handle_with_local_actions(
        &mut self,
        event: &SDL_Event,
        local_actions: bool,
        queue: &mut InputQueue,
    ) -> Option<Action> {
        let pad_settings = self.pad_settings();
        let forced_ctype = self.forced_ctype;
        let motion = self.motion;
        let mask = self.active_mask();
        let back_opens_menu = self.back_opens_menu;
        let guide_hold = local_actions.then_some(self.guide_hold).flatten();
        let quit = quit_mask(self.quit_combo);
        let menu_combo = menu_combo_mask(self.menu_combo, self.quit_combo);
        let menu_also = menu_also_mask(self.menu_combo, self.quit_combo);
        let mouse_emulation = self.mouse_emulation;
        let precision = self.mouse_fixed_step;
        let touchpad_as_mouse = self.touchpad_as_mouse;
        let rules = self.shortcut_rules(local_actions);
        // SAFETY: union members read by event type.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            match kind {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP => {
                    let b = event.gbutton;
                    #[cfg(target_os = "linux")]
                    let system_button = self.local_steam_buttons
                        && (i32::from(b.button) == SDL_GAMEPAD_BUTTON_GUIDE.0
                            || i32::from(b.button) == SDL_GAMEPAD_BUTTON_MISC1.0);
                    let peers = self.peers(b.which, queue.controller_identity());
                    let button_combos = &self.button_combos;
                    let pad = self.pads.iter_mut().find(|p| p.id == b.which)?;
                    #[cfg(target_os = "linux")]
                    if system_button
                        && (pad.is_steam_virtual()
                            || steam_deck_imu::is_steam_deck_pad(pad.usb_id, &pad.name))
                    {
                        return None;
                    }
                    if let Some(imu) = &pad.deck_imu {
                        imu.steam_button(b.button, b.down, b.timestamp);
                    }
                    let raw = pad.raw_all_buttons();
                    pad::watch(&mut pad.shortcut_gate, rules, raw);
                    nightjar_policy::controller::pad_combo::SdlGate::watch(
                        &mut pad.combo_gate,
                        !button_combos.is_empty(),
                        raw,
                    );
                    if i32::from(b.button) == SDL_GAMEPAD_BUTTON_MISC2.0 {
                        // The Switch 2 controllers' C button: not mapped, sent as itself.
                        if pad.c_down != b.down {
                            let now = std::time::Instant::now();
                            if b.down
                                && (pad.pass_combos_on(button_combos, rules.here, now)
                                    | pad.pass_select_on(rules, now))
                            {
                                pad.update_with(pad_settings, forced_ctype);
                                send_state(pad, peers, mask, queue);
                            }
                            pad.c_down = b.down;
                            pad.update_with(pad_settings, forced_ctype);
                            send_state(pad, peers, mask, queue);
                        }
                        return None;
                    }
                    if usize::from(b.button) >= BUTTON_MAP.len() {
                        return None;
                    }
                    if touchpad_as_mouse && i32::from(b.button) == SDL_GAMEPAD_BUTTON_TOUCHPAD.0 {
                        if !pad.refused {
                            pad.touchpad.button(b.down, queue);
                        }
                        return None;
                    }
                    let flag = 1 << b.button;
                    // With "Back button as Guide" Back is the PC's Guide, held for the menu like
                    // Guide (as on Android); its bit stays Back's for the local chords below.
                    let guide = i32::from(b.button) == SDL_GAMEPAD_BUTTON_GUIDE.0
                        || (pad_settings.back_as_guide
                            && i32::from(b.button) == SDL_GAMEPAD_BUTTON_BACK.0);
                    if guide_hold.is_some() && guide {
                        let now = std::time::Instant::now();
                        match (b.down, pad.guide) {
                            (true, held) => {
                                // A tap still going out ends first.
                                if matches!(held, Guide::Tapped(_)) {
                                    pad.raw_buttons &= !pad.guide_bit;
                                    pad.update_with(pad_settings, forced_ctype);
                                    send_state(pad, peers, mask, queue);
                                }
                                if pad.raw_buttons != 0 {
                                    // Guide joining held buttons is a chord (a quit combo with Guide): it goes through.
                                    pad.guide = Guide::Passed;
                                } else {
                                    pad.guide = Guide::Held(now);
                                    pad.guide_bit = flag;
                                    return None;
                                }
                            }
                            (false, Guide::Held(_)) => {
                                // Let go before the menu: the PC gets the whole press, and `guide_tick` its release.
                                pad.raw_buttons |= flag;
                                pad.guide_bit = flag;
                                pad.guide = Guide::Tapped(now);
                                pad.update_with(pad_settings, forced_ctype);
                                send_state(pad, peers, mask, queue);
                                return None;
                            }
                            (false, Guide::Opened | Guide::Tapped(_)) => {
                                if pad.guide == Guide::Opened {
                                    pad.guide = Guide::Up;
                                }
                                return None;
                            }
                            // Passed with a chord: released below like any button.
                            (false, Guide::Up | Guide::Passed) => pad.guide = Guide::Up,
                        }
                    } else if b.down && matches!(pad.guide, Guide::Held(_)) {
                        // Another button while Guide is held: a chord for the PC (Steam's Guide chords), Guide first.
                        pad.raw_buttons |= pad.guide_bit;
                        pad.guide = Guide::Passed;
                    }
                    // Local escape chords use physical buttons even when remapped or disabled.
                    // Start+Back by default, and then Start+Back+LB+RB as well (`menu_also`).
                    let menu = menu_also;
                    if back_opens_menu && i32::from(b.button) == SDL_GAMEPAD_BUTTON_BACK.0 {
                        if !local_actions {
                            pad.back_waiting = false;
                            return None;
                        }
                        // Back is Nightjar's and never reaches the PC. Pressed while only buttons of
                        // a quit combo with Select are held, it waits for the combo's last button
                        // and opens the controls on release if the combo doesn't complete.
                        if !b.down {
                            return std::mem::take(&mut pad.back_waiting).then_some(Action::Menu);
                        }
                        let held = pad.raw_buttons | flag;
                        if held != quit && held != menu && held != menu_combo {
                            pad.back_waiting = pad.raw_buttons != 0
                                && (held & !quit == 0 || waits_for(held, menu));
                            return (!pad.back_waiting).then_some(Action::Menu);
                        }
                        pad.back_waiting = true;
                    } else if b.down {
                        pad.raw_buttons |= flag;
                    } else {
                        pad.raw_buttons &= !flag;
                    }
                    let held = pad.raw_buttons
                        | if pad.back_waiting {
                            1 << SDL_GAMEPAD_BUTTON_BACK.0
                        } else {
                            0
                        };
                    if local_actions
                        && b.down
                        && (held == quit || held == menu || (menu_combo != 0 && held == menu_combo))
                    {
                        let action = if held == quit {
                            Action::Quit
                        } else {
                            Action::Menu
                        };
                        pad.raw_buttons = 0;
                        pad.deck_extra_sdl = 0;
                        pad.shortcut_gate = None;
                        pad.combo_gate = None;
                        pad.c_down = false;
                        pad.back_waiting = false;
                        pad.raw_axes = [0; 6];
                        pad.mouse.release(queue);
                        pad.touchpad.release(queue);
                        pad.cancel_touchpad_contacts_for(forced_ctype, queue);
                        pad.update_with(pad_settings, forced_ctype);
                        send_state(pad, peers, mask, queue);
                        return Some(action);
                    }
                    let now = std::time::Instant::now();
                    let raw_all = pad.raw_all_buttons();
                    let mut fired_before = None;
                    if let Some((before_sdl, before_inj)) =
                        pad.step_combos(raw_all, button_combos, rules.here, now)
                    {
                        let (fb, sc_before) = pad.step_shortcuts(before_sdl, rules, now);
                        fired_before = fb;
                        if let Some(sc_before) = sc_before {
                            pad.update_from_injected(
                                sc_before,
                                before_inj,
                                pad_settings,
                                forced_ctype,
                            );
                            send_state(pad, peers, mask, queue);
                        }
                        let visible_before = match &pad.shortcut_gate {
                            Some(gate) => gate.visible(before_sdl),
                            None => before_sdl,
                        };
                        pad.update_from_injected(
                            visible_before,
                            before_inj,
                            pad_settings,
                            forced_ctype,
                        );
                        send_state(pad, peers, mask, queue);
                    }
                    let (visible_sdl, injected) = pad.combo_visible_sdl(raw_all);
                    let (fired, before) = pad.step_shortcuts(visible_sdl, rules, now);
                    if let Some(before) = before {
                        pad.update_from_injected(before, injected, pad_settings, forced_ctype);
                        send_state(pad, peers, mask, queue);
                    }
                    pad.update_with(pad_settings, forced_ctype);
                    if pad.refused {
                        return None;
                    }
                    let mut mouse_report = pad.report();
                    if !pad.mouse.active && injected != 0 {
                        // Do not let an active combo target (e.g. A/B) fire a stray click on the
                        // frame Start-hold toggles controller mouse mode on.
                        mouse_report.buttons &= !injected;
                    }
                    let action = pad.mouse.update_with_toggle(
                        mouse_report,
                        mouse_emulation,
                        local_actions,
                        precision,
                        std::time::Instant::now(),
                        queue,
                    );
                    if action == Some(true)
                        && let Some(gate) = &mut pad.combo_gate
                    {
                        gate.off_sdl(raw_all);
                        pad.update_with(pad_settings, forced_ctype);
                    }
                    send_state(pad, peers, mask, queue);
                    return fired_before
                        .or(fired)
                        .map(Action::Shortcut)
                        .or(action.map(Action::Mouse));
                }
                SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                    let a = event.gaxis;
                    let peers = self.peers(a.which, queue.controller_identity());
                    let button_combos = &self.button_combos;
                    let pad = self.pads.iter_mut().find(|p| p.id == a.which)?;
                    if let Some(imu) = &pad.deck_imu {
                        imu.steam_trigger(a.axis, a.value, a.timestamp);
                    }
                    let before = *pad.raw_axes.get(usize::from(a.axis))?;
                    let value = pad.trigger_here(a.axis, a.value);
                    if pad::pulls_trigger(a.axis, before, value) {
                        let now = std::time::Instant::now();
                        if pad.pass_combos_on(button_combos, rules.here, now)
                            | pad.pass_select_on(rules, now)
                        {
                            pad.update_with(pad_settings, forced_ctype);
                            send_state(pad, peers, mask, queue);
                        }
                    }
                    pad.raw_axes[usize::from(a.axis)] = value;
                    pad.update_with(pad_settings, forced_ctype);
                    send_state(pad, peers, mask, queue);
                }
                SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
                | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
                | SDL_EVENT_GAMEPAD_TOUCHPAD_UP => {
                    let t = event.gtouchpad;
                    let pad = self.find(t.which)?;
                    if pad.refused {
                        return None;
                    }
                    if touchpad_as_mouse {
                        pad.touchpad.touch(&t, queue);
                        return None;
                    }
                    // A pad pinned as Xbox told the host it has no touchpad.
                    if drops_motion_and_touchpad_for(pad.mapping.effective_connect_as(forced_ctype))
                    {
                        return None;
                    }
                    let contact = (t.touchpad as u8, t.finger as u32);
                    let phase = match kind {
                        SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN => {
                            if !pad.touchpad_contacts.contains(&contact)
                                && pad.touchpad_contacts.len() < 8
                            {
                                pad.touchpad_contacts.push(contact);
                            }
                            touch_event::DOWN
                        }
                        SDL_EVENT_GAMEPAD_TOUCHPAD_UP => {
                            pad.touchpad_contacts.retain(|&c| c != contact);
                            touch_event::UP
                        }
                        _ => {
                            if !pad.touchpad_contacts.contains(&contact)
                                && pad.touchpad_contacts.len() < 8
                            {
                                pad.touchpad_contacts.push(contact);
                            }
                            touch_event::MOVE
                        }
                    };
                    let _ = queue.send_controller_touch(
                        pad.sent_as,
                        phase,
                        contact.0,
                        contact.1,
                        t.x,
                        t.y,
                        t.pressure,
                    );
                }
                SDL_EVENT_GAMEPAD_SENSOR_UPDATE if motion => {
                    let s = event.gsensor;
                    let pad = self.find(s.which)?;
                    if pad.refused || !pad.exposes_motion_for(forced_ctype) {
                        return None;
                    }
                    let [x, y, z] = s.data;
                    match SDL_SensorType(s.sensor) {
                        SDL_SENSOR_ACCEL => {
                            let _ = queue.send_controller_motion(
                                pad.sent_as,
                                motion_type::ACCEL,
                                x,
                                y,
                                z,
                            );
                        }
                        SDL_SENSOR_GYRO => {
                            let deg = 57.295_78;
                            let [x, y, z] = pad.mapping.map_gyro([x * deg, y * deg, z * deg]);
                            let _ = queue.send_controller_motion(
                                pad.sent_as,
                                motion_type::GYRO,
                                x,
                                y,
                                z,
                            );
                        }
                        _ => {}
                    }
                }
                SDL_EVENT_JOYSTICK_BATTERY_UPDATED => {
                    let b = event.jbattery;
                    let pad = self.find(b.which)?;
                    send_battery(pad, b.state, b.percent, queue);
                }
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod chords_tests;
#[cfg(test)]
mod combo_tests;
#[cfg(test)]
mod players_tests;
#[cfg(test)]
mod shortcut_tests;
#[cfg(test)]
mod slots_tests;
#[cfg(test)]
mod tests;
