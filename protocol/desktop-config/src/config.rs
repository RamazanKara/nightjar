//! What Nightjar remembers between runs: the client identity, the paired hosts with their
//! pinned certificates, and the settings. JSON files in the platform config directory
//! (`%APPDATA%\Nightjar` on Windows, `~/.config/nightjar` on Linux).

mod art;
mod defaults_gen;
mod enums;
mod host;
mod migrate;
mod override_fields;
mod profiles;
mod store;

#[cfg(test)]
use std::collections::BTreeMap;

#[cfg(test)]
use nightjar_policy::http::NativeLibrary;
use serde::{Deserialize, Serialize};

use crate::strings::en;

#[cfg(test)]
use art::art_app;
pub use art::ArtFiles;
pub use defaults_gen::{
    CONTROL_CENTER_SCALE_STEPS, DEADZONE, DESKTOP_OVERRIDE_KEYS, DESKTOP_SETTING_KEYS,
    DISPLAY_SCALES, GUIDE_HOLD_MS, MIC_GAIN, MIC_GAIN_STEP, RENDER_SCALE, SHARP_COLOR_KEYS,
    UI_ZOOM_STEPS,
};
pub use enums::*;
pub use host::*;
pub use profiles::*;
#[cfg(test)]
use store::HOTKEYS_FILE;
pub use store::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema migration marker for `settings.json` (1 = one-time `auto_reconnect` and `ui_zoom`
    /// default migrations applied; 2 = one-time `mouse_mode` Capture -> Automatic default
    /// migration applied).
    pub settings_version: u32,
    /// 0x0 is the display's native resolution.
    pub width: u32,
    pub height: u32,
    /// Relative-to-Native resolution scale in percent (100 is full native; 0 reads as 100).
    /// Applies while `width == 0 || height == 0`, preserving the active monitor's aspect ratio.
    pub native_scale: u32,
    /// 0 is the display's refresh rate.
    pub fps: u32,
    /// 0 picks a bitrate for the resolution and rate.
    pub bitrate_kbps: u32,
    /// "Lower bitrate", the one adaptive bitrate setting: The PC decides (default), Lower it sooner
    /// (this device's busy-network controller, or its loss over mid-stream rate changes (0x553C) on
    /// a PC that takes them) or Never: keep my bitrate (a PC that takes rate changes is told once to
    /// hold the stream's own bitrate).
    pub lower_bitrate: nightjar_policy::choices::LowerBitrate,
    pub adaptive_quality: QualityMode,
    pub quality_min_short_edge: u32,
    pub quality_min_fps: u32,
    pub codec: CodecPreference,
    pub hdr: bool,
    /// "HDR brightness follows the desktop" (Linux): an HDR stream on a Wayland desktop scales
    /// with the desktop's brightness instead of showing at the brightness the PC sends
    /// (`stream::wl_scanout::Brightness`). Off: the PC's absolute brightness, which HDR10 means
    /// and direct scanout needs.
    pub hdr_desktop_brightness: bool,
    /// "HDR format" (Android's `list_hdr_format`): what an HDR stream may ask for.
    pub hdr_format: nightjar_policy::video_codec::hdr::HdrFormatChoice,
    /// "Sharper colored text" (`nightjar_core::sharp_color`): offers native 4:4:4 (and packed
    /// 4:4:4 fallback where both ends support it).
    pub prefer_yuv444: bool,
    /// "10-bit color (SDR)" (Experimental): offers Main10 without asking for HDR.
    pub sdr_10bit: bool,
    pub audio: AudioChannels,
    /// Preferred SDL playback device name; empty uses the OS default audio output.
    pub audio_output_device: String,
    pub play_audio_on_host: bool,
    /// "Mute audio": the stream's audio is received and never opened on an output
    /// (`pipeline::audio_renderer`).
    pub mute_audio: bool,
    /// "Mute in background": the stream's sound is silenced while the window is not focused
    /// (`Streaming::audio_follows_focus`); the stream and its timing go on.
    pub mute_on_focus_loss: bool,
    /// Ask the PC for PCM audio instead of Opus (`pipeline::passthrough_codecs`).
    pub audio_passthrough: bool,
    pub window_mode: WindowMode,
    /// Keep the desktop launcher in an ordinary window even when `window_mode` is Fullscreen or
    /// Borderless; streams still use `window_mode`. Ignored under gamescope and KMS.
    pub windowed_launcher: bool,
    pub video_scaling: VideoScaling,
    pub align_video_top: bool,
    /// The display has variable refresh (G-Sync, FreeSync, HDMI VRR); enables Real VRR and
    /// tear-free pacing automatically.
    pub vrr: bool,
    /// Without VRR: wait for the display's refresh (no tearing).
    pub vsync: bool,
    /// Without VRR: how pictures wait for the display (Android's `frame_pacing`).
    pub frame_pacing: FramePacing,
    /// Fractional V-Sync (Android's `checkbox_fractional_vsync`): with V-Sync pacing on a display
    /// that refreshes at 2 to 4 times the stream's rate, each picture stays for exactly that many
    /// refreshes (`nightjar_policy::vsync::refreshes_per_frame`). The client holds each picture until
    /// the refresh that opens its turn and keeps the swap chain's sync interval at 1.
    pub fractional_vsync: bool,
    /// The performance overlay is on (Android's `checkbox_enable_perf_overlay`), showing
    /// `overlay_mode` in the `overlay_position` corner. The stream menu and its shortcut change
    /// these and keep them.
    pub overlay: bool,
    pub overlay_mode: OverlayMode,
    pub overlay_position: OverlayCorner,
    /// How opaque the performance overlay is, in percent (`OVERLAY_OPACITY`, Android's
    /// `performance_overlay_opacity`); 100 is how it always looked.
    pub overlay_opacity: u32,
    /// Append this device's battery percentage and local clock time to the compact performance overlay.
    pub compact_overlay_device_info: bool,
    pub mouse_mode: MouseMode,
    pub mouse_speed: u32,
    pub mouse_nav_buttons: bool,
    /// A touchpad's fingers go to a PC that takes touchpad contacts (Foundation Sunshine,
    /// Rubylight) instead of the pointer the system makes of them: Raw Input on Windows, evdev
    /// on Linux, the trackpad's touches on macOS.
    pub native_touchpad: bool,
    pub right_alt_as_meta: bool,
    /// macOS only: swap Command (`LGUI`/`RGUI`) with Alt (`LALT`/`RALT`) so Command sends Alt and
    /// Option sends the Windows key (when Send system keys is enabled).
    pub swap_macos_modifiers: bool,
    /// Send Alt+Tab, the Windows key and similar to the host while the stream has focus.
    pub capture_system_keys: bool,
    /// With `capture_system_keys`: only while the stream's window is full screen (the Fullscreen
    /// and Borderless window modes); in a window those keys stay with this computer.
    pub system_keys_fullscreen_only: bool,
    /// "Controllers" not Off ([`nightjar_policy::controllers::Controllers`]): controller input goes to the PC.
    pub controllers: bool,
    /// "Controllers" A player each: every controller is its own player; off sends them all as
    /// player 1. Kept while `controllers` is off. On by default, as before it was a choice.
    pub multi_controller: bool,
    /// Layered emulated controller override (`"auto"`, `"xbox"`, `"playstation"`, `"nintendo"`,
    /// `"steam"`, or a Rubylight-specific `rlGamepad` token such as `"vhf_xbox_one"`).
    pub emulated_controller: String,
    /// Nintendo layout: swap A/B and X/Y.
    pub swap_face_buttons: bool,
    pub controller_motion: bool,
    pub controller_audio: bool,
    pub back_opens_menu: bool,
    /// "Back button as Guide": the controller's Back (Select, View) sends Guide to the PC (Android's
    /// `checkbox_back_as_guide`). Off by default, as on Android.
    pub back_as_guide: bool,
    /// Holding the controller's Guide (Home) button this long opens the stream menu; a shorter
    /// press still goes to the PC. 0 is off (one of [`GUIDE_HOLD_MS`], Android's stored values).
    pub guide_hold_ms: u32,
    pub gamepad_quit_combo: GamepadQuitCombo,
    /// Buttons held together that open the Control Center, and close it again: Start+Select unless
    /// another is chosen, none when Unset; never the quit combo ([`crate::gamepad_types::menu_combo_mask`]).
    pub gamepad_menu_combo: GamepadMenuCombo,
    /// What Y, X, LB and RB run while the stream menu is open; a button not here keeps its own.
    pub stream_menu_buttons: nightjar_policy::stream_menu::Buttons,
    pub controller_mouse: bool,
    pub analog_scrolling: AnalogScrolling,
    pub mouse_fixed_step: bool,
    /// Controller mouse sensitivity in percent (25 to 200; 100 is default).
    pub mouse_emulation_sensitivity: u32,
    pub gamepad_touchpad_as_mouse: bool,
    /// "Stick dead zone" in percent of the stick's travel, for every controller whose buttons
    /// page sets none of its own (`gamepad::Mapping::deadzone` 0). 0 by default, as before.
    pub deadzone: u32,
    /// "Stick outer dead zone" in percent of outer stick travel saturated to full deflection,
    /// likewise for `gamepad::Mapping::stick_outer_deadzone`. 0 by default.
    pub stick_outer_deadzone: u32,
    /// "Trigger dead zone" in percent, likewise for `gamepad::Mapping::trigger_deadzone`.
    pub trigger_deadzone: u32,
    pub disable_rumble: bool,
    /// "Rumble feel": the curve the host's motor levels pass through (`nightjar_policy::rumble`, Android's `list_rumble_feel`).
    pub rumble_feel: nightjar_policy::rumble::RumbleFeel,
    /// Keep sending controller input while the window is in the background.
    pub background_controllers: bool,
    pub decoder: DecoderPreference,
    /// PyroWave: reconstruct on the GPU with the PyroWave library (the default, where it measured
    /// better on every leg, docs/pyrowave-decode.md) or on the CPU.
    pub pyrowave_decoder: PyroWaveDecoder,
    /// What draws the window on Linux ([`Renderer`]); for the whole app, not a PC's or a profile's.
    pub renderer: Renderer,
    /// The GPU on a Windows PC with two ([`GraphicsCard`]); for the whole app.
    pub graphics_card: GraphicsCard,
    /// Where Nightjar shows itself on Linux ([`DisplayOutput`]); for the whole app, read at start.
    pub display_output: DisplayOutput,
    /// Opt-in SteamOS pre-stream recovery for BenQ GR10 docks when a VRR-capable display loses its
    /// DRM `vrr_capable` state. Off by default; has zero effect on non-Steam-Deck / non-GR10 hardware.
    pub steamos_dock_vrr_recovery: bool,
    pub microphone: bool,
    /// Echo cancellation on the microphone (`stream::microphone`), automatic by default.
    pub mic_echo_cancel: MicEcho,
    /// "Microphone gain" in percent, applied before the microphone is encoded (Android's
    /// `seekbar_mic_gain`, 25-400 in steps of 5). 100 by default: unchanged.
    pub mic_gain: u32,
    /// Preferred SDL recording device name; empty uses the OS default microphone.
    pub mic_input_device: String,
    /// "Noise suppression" on the microphone (Android's `checkbox_mic_noise_suppression`):
    /// WebRTC's noise suppressor before Opus (`stream::mic_dsp`), or the Windows voice DSP's own
    /// with echo cancellation. On by default, as on Android and as that DSP already runs it.
    pub mic_noise_suppression: bool,
    /// "Automatic gain" on the microphone (Android's `checkbox_mic_auto_gain`): WebRTC's AGC2
    /// adaptive digital gain before Opus (`stream::mic_dsp`). Off by default.
    pub mic_auto_gain: bool,
    pub cursor_shapes: bool,
    /// "Wait through network dropouts": one of `nightjar_policy::recovery::NETWORK_GRACE_CHOICES_S`
    /// in ms, or Off (anything up to the connection's own timeout; 3 s by default).
    pub network_grace_ms: u32,
    /// "Hide connection warnings": a stream shows no warnings about a poor connection (Android's
    /// `checkbox_disable_warnings`). Off by default.
    pub hide_connection_warnings: bool,
    /// Client roaming (Experimental): keep the stream when this device changes networks, with a
    /// Rubylight PC that supports it. On by default.
    pub client_roaming: bool,
    /// Let client roaming move the stream onto a metered network. Off by default.
    pub roaming_metered: bool,
    /// Jumbo video packets (Android's `jumbo_frames`): on a PC that offers more than 1400-byte
    /// packets and a stream whose pre-flight probe passes at the larger size, video packets carry
    /// up to the offer (8192 at most). Fewer, larger packets save CPU and interrupts at high
    /// bitrates; every hop must carry 9000-byte frames. Off by default.
    pub jumbo_frames: bool,
    /// `--packet-size`: a video packet size for this run only, including the encryption header
    /// (0 follows the stream's route and the setting). Never above the PC's per-stream offer.
    #[serde(skip)]
    pub packet_size: u32,
    /// "Play over the internet" (Android's `checkbox_internet_play`): after the local network,
    /// IPv6 and a forwarded port, reach a PC that offers it through a punched path
    /// (`nightjar_core::internet`). On by default: at home the local network answers first.
    pub internet_play: bool,
    /// Wake-on-LAN (Android's `checkbox_wake_on_lan`): allow Nightjar to send Wake-on-LAN
    /// magic packets when waking a sleeping PC. On by default.
    pub wake_on_lan: bool,
    /// USB forwarding (Experimental): attach USB devices plugged in here to the PC from the
    /// stream controls (src/usb.rs). Off by default.
    pub usb_forwarding: bool,
    /// The USB devices (vendor:product, `usb::auto_key`) attached to the PC whenever they are
    /// plugged in during a stream; ticked per device in the stream controls. Empty by default.
    pub usb_auto: Vec<String>,
    /// Clipboard sync: what is copied here goes on the PC's clipboard and the PC's copies come
    /// here, as text, with a Rubylight PC that allows this device its clipboard (0x5508,
    /// stream/clipboard_sync.rs). Off by default.
    pub clipboard_sync: bool,
    /// "Keyboard follows text fields" (Android's `checkbox_keyboard_follows_text_fields`): a PC that
    /// reports its text fields (0x553B) is asked to, so the on-screen keyboard opens and closes
    /// with them where SDL has one (stream/text_field.rs). On by default.
    pub keyboard_follows_text_fields: bool,
    /// Dual screen mode (Android's `checkbox_dual_screen`): with a second monitor and a PC that keeps
    /// a device's second stream beside its first, a stream starts a second one of the same game,
    /// full screen on the other monitor (`second_screen.rs`). Off by default.
    pub dual_screen: bool,
    /// The second screen's resolution (Android's `list_resolution_screen2`); 0x0 is its monitor's
    /// own size.
    pub second_screen_width: u32,
    pub second_screen_height: u32,
    /// "Recover interrupted streams". On by default, as on Android.
    pub auto_reconnect: bool,
    pub virtual_display: bool,
    /// "PC render resolution": the percent of the stream resolution the PC renders its virtual
    /// display at (`scaleFactor`), as on Android. Kept in `RENDER_SCALE` when read: older versions
    /// offered up to 300 %.
    #[serde(deserialize_with = "migrate::render_scale")]
    pub virtual_display_scale: u32,
    /// "PC display scaling": the Windows scale (text and interface size) of the virtual
    /// display, in percent (`rlDisplayScale`); 0 keeps the PC's own setting. A saved scale
    /// Windows does not offer reads as 0, as on Android: the PC would refuse the launch.
    #[serde(deserialize_with = "migrate::display_scale")]
    pub virtual_display_dpi: u32,
    pub host_display: HostDisplay,
    /// The video FEC asked for at launch from a PC that lets the client choose it.
    pub error_correction: ErrorCorrection,
    /// RTX HDR for this PC's streams (`rlRtxHdr`): on or off over the PC's app setting, or
    /// `None` to follow it. Offered on a PC's own settings when its host reports it
    /// (`NvidiaEnhancements`).
    pub rtx_hdr: Option<bool>,
    /// RTX Video enhancement for this PC's streams (`rlRtxVideo`), as `rtx_hdr`.
    pub rtx_video: Option<bool>,
    pub full_range: bool,
    pub upscaling: Upscaling,
    pub upscale_sharpness: u32,
    /// Frame Warp (Android's `checkbox_frame_warp`): with a PC that offers it, each present moves
    /// the picture by the mouse and right-stick input the PC had not seen when it rendered it,
    /// keeping the HUD in place (`stream::frame_warp`). Off by default.
    pub frame_warp: bool,
    /// What a cold start opens (Android's `list_open_on_start`). Not a per-PC or per-game override.
    pub open_on_start: OpenOnStart,
    /// Open on Home (Continue playing, the library across PCs) when a paired PC has the
    /// Rubylight native API. Off starts on the list of PCs. Not a per-PC or per-game override.
    pub console_home: bool,
    /// The simple layer's choices (Android's `simple_smoothness`, `simple_picture`, `simple_hdr`):
    /// three plain settings that write the concrete values above when a player picks one in Settings.
    /// A player who never opens the simple layer keeps every default above untouched.
    pub simple_smoothness: nightjar_policy::simple_profile::Smoothness,
    pub simple_picture: nightjar_policy::simple_profile::Picture,
    pub simple_hdr: nightjar_policy::simple_profile::Hdr,
    /// A click on a PC that runs a game goes straight back into it instead of opening its
    /// library (Android's `checkbox_quick_resume`). Not a per-PC or per-game override.
    pub quick_resume: bool,
    /// Subtle interface sounds on menu focus, confirm, back, and launch (muted while streaming).
    pub ui_sounds: bool,
    /// Offer Input-only in a game's menu on PCs whose host has no Input-only mode of its own: a
    /// small ordinary stream whose video and audio are not shown or played (Android's
    /// `checkbox_input_only_any_host`). Not a per-PC or per-game override.
    pub input_only_any_host: bool,
    /// Home's View: its library rows as lines or whole, by store or as one, and the cover size.
    pub home_layout: HomeLayout,
    pub home_group: HomeGroup,
    pub home_card_size: CardSize,
    /// What Home's rows and All games sort by, and which way.
    pub home_sort: HomeSort,
    pub home_order: HomeOrder,
    /// Settings' "More settings" fold, as the user last chose it (Android keeps it the same way): no
    /// setting, so no row, reset, profile or per-PC or per-game value has it. A search or a link
    /// that opens the fold for a section behind it does not change it.
    pub settings_more_open: bool,
    /// The PC Home's "Set up for this device and …" card is about, offered once after the first
    /// pairing and cleared when dismissed. No setting, as `settings_more_open`.
    pub setup_card_host: Option<u64>,
    /// The card was offered on this install: it never comes back, even after every PC is unpaired.
    pub setup_card_seen: bool,
    /// The launcher's size in percent: one of [`UI_ZOOM_STEPS`], or 0 for Auto, which follows the
    /// screen's height (`nightjar-desktop-ui`'s `ui::viewport_scale`). Not a per-PC or per-game override.
    pub ui_zoom: u32,
    /// The in-stream Control Center's size in percent: one of [`CONTROL_CENTER_SCALE_STEPS`], or 0
    /// for Auto, which follows `ui_zoom`. Does not scale the stream or launcher. Not a per-PC or
    /// per-game override.
    pub control_center_scale: u32,
    /// Brighter text, black surfaces and thicker outlines and focus rings.
    pub high_contrast: bool,
    /// "Show debug settings" (Android's `checkbox_show_debug_settings`): the settings list shows the
    /// Debug section. It shows anyway while a Debug setting is not at its default. Not a per-PC or
    /// per-game override.
    pub show_debug_settings: bool,
    /// "Theme" (Android's `ThemeChoice`, stored there as `theme`; the switches
    /// `checkbox_always_dark` and `checkbox_oled_black` before): the system's light or dark, the
    /// night look, or OLED black.
    pub theme: Theme,
    pub reduce_motion: ReduceMotion,
    pub language: Language,
    /// Windows and AppImage: look for a newer stable release once per launch (update_check.rs).
    pub check_updates: bool,
    /// Desktop-only: act as a wake relay on this local network so paired devices away from home
    /// can wake PCs on this LAN. Off by default; paused while streaming.
    pub wake_relay: bool,
    /// Desktop-only: hide Nightjar to the system tray when closing the window instead of quitting,
    /// keeping background features like the LAN wake relay running. Off by default.
    pub minimize_to_tray: bool,
    /// Desktop-only: confine the mouse cursor to the stream video rectangle while focused in
    /// windowed or multi-monitor play. Releases on Alt+Tab, Control Center, or input release.
    pub pointer_region_lock: bool,
    /// Desktop-only: disable controller navigation of the launcher UI while preserving full
    /// in-stream gamepad passthrough. Off by default.
    pub disable_ui_gamepad: bool,
    /// Show a draggable translucent ruby button inside the stream window to open the Control
    /// Center on tap or click. Defaults on on iOS; auto-hides in desktop Captured mouse mode.
    pub floating_stream_button: bool,
    /// Mobile / touchscreen stream input mode (Android's `touch_mode`).
    pub touch_mode: nightjar_policy::touch_modes::TouchMode,
    /// Action for a 3-finger quick tap during a stream (Android's `list_three_finger_tap`).
    pub three_finger_tap: nightjar_policy::touch_modes::FingerTapAction,
    /// Action for a 4-finger quick tap during a stream (Android's `list_four_finger_tap`).
    pub four_finger_tap: nightjar_policy::touch_modes::FingerTapAction,
    /// Allow two-finger pinch to zoom and pan the stream picture (Android's `checkbox_pinch_to_zoom`).
    pub pinch_to_zoom: bool,
    /// Show the virtual on-screen touch gamepad during a stream (Android's `checkbox_show_onscreen_controls`).
    pub show_onscreen_controls: bool,
    /// Automatically hide on-screen controls while a physical gamepad is connected.
    pub osc_auto_hide: bool,
    /// Show only L3 and R3 touch buttons (for mobile grips lacking clickable sticks).
    pub osc_only_l3_r3: bool,
    /// On-screen controller opacity in percent (10 to 100).
    pub osc_opacity: u32,
    /// Global on-screen controller scale in percent (60 to 160).
    pub osc_scale: u32,
    /// On-screen analog stick anchor behavior (Floating or Fixed).
    pub osc_stick_mode: nightjar_policy::onscreen_pad::OscStickMode,
    /// Trigger subtle Taptic Engine feedback when pressing on-screen controls.
    pub osc_haptics: bool,
    /// Preferred screen orientation during a mobile stream.
    pub stream_orientation: nightjar_policy::touch_modes::StreamOrientation,
    /// Keep the stream picture clear of notch, Dynamic Island, and rounded corners.
    pub safe_area_fit: bool,
    /// Manual picture horizontal offset in thousandths of the screen side (`-150..=150`).
    pub picture_position_x: i32,
    /// Manual picture vertical offset in thousandths of the screen side (`-150..=150`).
    pub picture_position_y: i32,
    /// Flip the stream display orientation 180 degrees.
    pub flip_screen: bool,
    /// Route game rumble to the device Taptic Engine when no rumble gamepad is active.
    pub device_haptics_fallback: bool,
    /// Synthesize real-time tactile feedback from stream audio (`nightjar_policy::audio_haptics`).
    pub audio_haptics: bool,
    /// Audio-to-haptics scene profile (Auto, Game, Music).
    pub audio_haptics_scene: nightjar_policy::audio_haptics::SceneMode,
    /// Audio-to-haptics output target (Device, Controller, Both).
    pub audio_haptics_target: nightjar_policy::audio_haptics::OutputTarget,
    /// Audio-to-haptics intensity in percent (25 to 200).
    pub audio_haptics_intensity: u32,
    /// Optional bitrate cap in kbps when streaming on cellular or metered networks (0 = auto).
    pub mobile_bitrate_kbps: u32,
    /// Boost display brightness to maximum while streaming HDR on mobile.
    pub hdr_max_brightness: bool,
    /// Use the device's built-in gyroscope and accelerometer when the gamepad lacks motion sensors.
    pub gamepad_motion_fallback: bool,
    /// Allow Bluetooth HFP microphone routing on mobile (may lower Bluetooth audio quality).
    pub mic_allow_bluetooth: bool,
}

impl Default for Settings {
    fn default() -> Self {
        defaults_gen::default_settings()
    }
}

/// The step to use for a stored size: the nearest one, so a hand-edited file still works. 0 is
/// Auto and stays 0.
pub fn nearest_zoom(percent: u32) -> u32 {
    if percent == 0 {
        return 0;
    }
    UI_ZOOM_STEPS
        .into_iter()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(100)
}

/// The step to use for a stored Control Center size: the nearest step in
/// [`CONTROL_CENTER_SCALE_STEPS`], or 0 for Auto (follows `ui_zoom`).
pub fn nearest_control_center_scale(percent: u32) -> u32 {
    if percent == 0 {
        return 0;
    }
    CONTROL_CENTER_SCALE_STEPS
        .into_iter()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(100)
}

/// The step after (`+1`) or before (`-1`) `percent`, kept inside the steps.
pub fn step_zoom(percent: u32, direction: i32) -> u32 {
    let at = UI_ZOOM_STEPS
        .iter()
        .position(|s| *s == nearest_zoom(percent))
        .unwrap_or(1);
    let at = (at as i32 + direction).clamp(0, UI_ZOOM_STEPS.len() as i32 - 1);
    UI_ZOOM_STEPS[at as usize]
}

impl Settings {
    /// Whether these settings draw through the GPU renderer, which Linux picks at start: SDL's
    /// "gpu" renderer runs the shader passes (packed full chroma, HDR, PyroWave, upscaling, and
    /// the plane pass that 4:4:4 and 10-bit pictures need).
    pub fn needs_gpu(&self) -> bool {
        self.gpu_need().is_some()
    }

    /// What in these settings needs the GPU renderer, for the log of a renderer switch; HDR comes
    /// last, so "HDR" means nothing else does.
    pub fn gpu_need(&self) -> Option<&'static str> {
        [
            (self.codec.is_pyrowave(), en("PyroWave")),
            (self.upscaling.is_shader() || self.upscaling == Upscaling::Ai, "upscaling"),
            (self.prefer_yuv444, "4:4:4"),
            (self.sdr_10bit, "10-bit SDR"),
            (self.hdr, en("HDR")),
        ]
        .into_iter()
        .find_map(|(on, why)| on.then_some(why))
    }
    /// Whether setting key `key` differs between `self` and `other`, without JSON serialization.
    pub fn field_differs(&self, other: &Self, key: &str) -> bool {
        override_fields::field_differs(self, other, key).unwrap_or(false)
    }
}

/// The settings page's name for what [`Settings::gpu_need`] found, for a refusal to translate.
pub fn gpu_need_label(need: &'static str) -> &'static str {
    match need {
        "packed full chroma" => en("4:4:4 full color"),
        "upscaling" => en("Upscaling"),
        "4:4:4" => en("4:4:4 full color"),
        "10-bit SDR" => en("10-bit SDR color"),
        other => other,
    }
}

/// A bitrate for a stream of this size and rate ([`nightjar_policy::bitrate::default_kbps`],
/// shared with the webOS app).
pub fn default_bitrate_kbps(width: u32, height: u32, fps: u32) -> u32 {
    nightjar_policy::bitrate::default_kbps(width, height, fps)
}

/// Translatable UI labels used by `config::enums` and `config::profiles`, kept in `config.rs`
/// so `strings::tests` scans every `en(...)` literal in one place.
pub(super) mod labels {
    use crate::strings::en;

    pub const FIT: &str = en("Fit");
    pub const FILL_CROP: &str = en("Fill (crop)");
    pub const STRETCH: &str = en("Stretch");
    pub const NATIVE_PIXELS: &str = en("1:1 pixels");
    pub const CPU: &str = en("CPU");
    pub const GPU: &str = en("GPU");
    pub const AUTOMATIC: &str = en("Automatic");
    pub const DESKTOP: &str = en("Desktop");
    pub const STRAIGHT_TO_DISPLAY: &str = en("Straight to the display");
    pub const POWER_SAVING: &str = en("Power saving");
    pub const HIGH_PERFORMANCE: &str = en("High performance");
    pub const STANDARD: &str = en("Standard");
    pub const STRONG: &str = en("Strong");
    pub const SUBTLE: &str = en("Subtle");
    pub const LOWEST_LATENCY: &str = en("Lowest latency");
    pub const BALANCED: &str = en("Balanced");
    pub const BALANCED_FPS_LIMIT: &str = en("Balanced with FPS limit");
    pub const SMOOTHEST_VIDEO: &str = en("Smoothest video (more delay)");
    pub const ON: &str = en("On");
    pub const OFF: &str = en("Off");
    pub const SYSTEM: &str = en("System");
    pub const DARK: &str = en("Dark");
    pub const OLED_BLACK: &str = en("OLED black");
    pub const LIGHT: &str = en("Light");
    pub const PREFER_MOTION: &str = en("Prefer motion");
    pub const PREFER_DETAIL: &str = en("Prefer detail");
    pub const SAVE_POWER: &str = en("Save power");
    pub const AI_ENHANCEMENT: &str = en("AI enhancement");
    pub const MICRO: &str = en("Micro");
    pub const COMPACT: &str = en("Compact");
    pub const STATISTICS: &str = en("Statistics");
    pub const DEBUG: &str = en("Debug");
    pub const TOP_LEFT: &str = en("Top left");
    pub const TOP_RIGHT: &str = en("Top right");
    pub const BOTTOM_LEFT: &str = en("Bottom left");
    pub const BOTTOM_RIGHT: &str = en("Bottom right");
    pub const SHOW_MY_PCS: &str = en("Show my PCs");
    pub const CONTINUE_LAST_GAME: &str = en("Continue my last game");
    pub const CHOSEN_GAME: &str = en("A chosen game");
    pub const GRID: &str = en("Grid");
    pub const LIST: &str = en("List");
    pub const ROWS: &str = en("Rows");
    pub const STORE: &str = en("Store");
    pub const TYPE: &str = en("Type");
    pub const COLLECTION: &str = en("Collection");
    pub const INSTALLATION: &str = en("Installation");
    pub const NONE: &str = en("None");
    pub const TITLE: &str = en("Title");
    pub const LAST_PLAYED: &str = en("Last played");
    pub const PLAY_TIME: &str = en("Play time");
    pub const HOST_ORDER: &str = en("Host order");
    pub const ASCENDING: &str = en("Ascending");
    pub const DESCENDING: &str = en("Descending");
    pub const SMALL: &str = en("Small");
    pub const MEDIUM: &str = en("Medium");
    pub const LARGE: &str = en("Large");
    pub const PROFILE_NAME_LEN: &str = en("Use a name between 1 and 32 characters.");
    pub const PROFILE_NAME_TAKEN: &str = en("A profile already uses that name.");
    pub const PROFILE_LIMIT: &str = en("You can save up to 50 profiles.");
    pub const PROFILE_NO_IDS: &str = en("No profile IDs available.");
}

#[cfg(test)]
mod tests;
