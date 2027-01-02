//! What Nightjar remembers between runs: the client identity, the paired hosts with their
//! pinned certificates, and the settings. JSON files in the platform config directory
//! (`%APPDATA%\Nightjar` on Windows, `~/.config/nightjar` on Linux).

mod art;
pub mod backup;
mod defaults_gen {
    include!(concat!(env!("OUT_DIR"), "/defaults_gen.rs"));
}
mod enums;
mod files;
mod host;
mod kinds;
mod merge;
mod migrate;
mod override_fields;
mod profiles;
mod start_bitrate;
mod store;

#[cfg(test)]
use std::collections::BTreeMap;

#[cfg(test)]
use nightjar_policy::http::NativeLibrary;
use serde::{Deserialize, Serialize};

use crate::strings::en;

pub use art::ArtFiles;
#[cfg(test)]
use art::art_app;
pub use defaults_gen::{
    CONTROL_CENTER_SCALE_STEPS, DEADZONE, DESKTOP_OVERRIDE_KEYS, DESKTOP_SETTING_KEYS,
    DISPLAY_SCALES, GUIDE_HOLD_MS, MIC_GAIN, MIC_GAIN_STEP, RENDER_SCALE, SHARP_COLOR_KEYS,
    UI_ZOOM_STEPS,
};
pub use enums::*;
pub use host::*;
pub use kinds::SETTINGS_TOGETHER;
pub(crate) use override_fields::{apply_field, capture_field};
pub use profiles::*;
pub use start_bitrate::*;
#[cfg(test)]
use store::HOTKEYS_FILE;
pub use store::*;

/// A build for Apple's App Store (`package-ios.py --app-store`), which refuses undocumented
/// interfaces: it has no way to an iPhone's Home Screen.
pub const APP_STORE: bool = match option_env!("NIGHTJAR_APP_STORE") {
    Some(value) => matches!(value.as_bytes(), b"1"),
    None => false,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema migration marker for `settings.json` (1 = one-time `auto_reconnect` and `ui_zoom`
    /// default migrations applied; 2 = one-time `mouse_mode` Capture -> Automatic default
    /// migration applied; 3 = one-time `hide_connection_warnings` false -> true default
    /// migration applied; 4 = on Windows, a Low latency saved while it was the default is asked
    /// about once, `balanced_pacing_notice`; 5 = one-time `wifi_keepawake` true -> false; 6 = on a
    /// Mac with Apple silicon, one-time `pyrowave_decoder` Cpu -> Gpu; 7 = Apple TV Top Shelf;
    /// 8 = webOS display phase lock becomes an explicit choice).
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
    /// "Turn on this screen's HDR for HDR streams" (Windows, `hdr_switch`): a screen that can show
    /// HDR and has it off in Windows is switched on for a stream with HDR turned on by hand, and
    /// back afterwards. For this computer's screens, not a PC's or a profile's.
    pub hdr_screen_switch: bool,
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
    /// "Native decoders": what may decode instead of FFmpeg with Nightjar's own hardware
    /// decoders (the native rungs in `stream::pipeline`).
    pub native_decoding: NativeDecoding,
    pub audio: AudioChannels,
    /// Preferred SDL playback device name; empty uses the OS default audio output.
    pub audio_output_device: String,
    /// "Spatial sound": this device or the PC places the sound around the player
    /// (`nightjar_policy::spatial_sound`).
    pub spatial_sound: bool,
    pub play_audio_on_host: bool,
    /// "Mute audio": the stream's audio is received and never opened on an output
    /// (`pipeline::audio_renderer`).
    pub mute_audio: bool,
    /// "Mute in background": the stream's sound is silenced while the window is not focused
    /// (`Streaming::audio_follows_focus`); the stream and its timing go on.
    pub mute_on_focus_loss: bool,
    /// Ask the PC for PCM audio instead of Opus (`pipeline::passthrough_codecs`).
    pub audio_passthrough: bool,
    /// "Sound quality": stereo 24-bit Hi-Res PCM rate choice (Linux only; `Standard` = 48 kHz).
    pub sound_quality: SoundQuality,
    /// "Sound buffer": the least sound waits for late packets (`audio_reserve::SoundBuffer`).
    pub sound_buffer: nightjar_policy::audio_reserve::SoundBuffer,
    /// Windows, and Linux with PipeWire: how much sound the output takes at a time
    /// ([`SoundPeriod`]). `NIGHTJAR_WASAPI_LOW_PERIOD` and `NIGHTJAR_AUDIO_LOW_PERIOD` win over it.
    pub sound_period: SoundPeriod,
    pub window_mode: WindowMode,
    /// Keep the desktop launcher in an ordinary window even when `window_mode` is Fullscreen or
    /// Borderless; streams still use `window_mode`. Ignored under gamescope and KMS.
    pub windowed_launcher: bool,
    pub video_scaling: VideoScaling,
    /// "Screen during a stream" (Android's `screen_timeout_minutes`): minutes without input after
    /// which a stream lets go of the screen (`nightjar_policy::screen_rest`); 0 keeps it on.
    pub screen_timeout_minutes: u32,
    pub align_video_top: bool,
    /// The display has variable refresh (G-Sync, FreeSync, HDMI VRR).
    pub vrr: bool,
    /// Tear-free VRR (Windows and Linux, with `vrr`): On (`true`, default) waits out a scan
    /// under way on Windows, commits synchronized flips on Linux KMS, and keeps `MAILBOX` on
    /// Wayland; Fastest (`false`) presents immediately (`IMMEDIATE` on Wayland, async flips on
    /// KMS, no scan-wait on Windows) for lowest latency and may tear.
    pub vrr_tear_free: bool,
    /// macOS on Apple silicon, with Variable refresh rate on: keep one processor core lightly
    /// awake while a Real VRR stream presents pictures, so they reach the display on time. Off by
    /// default, and rests on battery or when the Mac gets hot. `NIGHTJAR_MAC_AWAKE` overrides it.
    pub mac_vrr_awake_core: bool,
    /// Without VRR: wait for the display's refresh (no tearing).
    pub vsync: bool,
    /// Without VRR: how pictures wait for the display (Android's `frame_pacing`).
    pub frame_pacing: FramePacing,
    /// Fractional V-Sync (Android's `checkbox_fractional_vsync`): with V-Sync pacing on a display
    /// that refreshes at 2 to 4 times the stream's rate, each picture stays for exactly that many
    /// refreshes (`nightjar_policy::vsync::refreshes_per_frame`). The client holds each picture until
    /// the refresh that opens its turn and keeps the swap chain's sync interval at 1.
    pub fractional_vsync: bool,
    /// Display phase lock (Android's `checkbox_phase_lock`): send display-latch timing reports
    /// (`0x5530`) to compatible hosts so captures land right before scanout.
    pub phase_lock: bool,
    /// Nightjar Root only, the app for rooted LG TVs: Game picture and sound while a stream runs.
    pub webos_game_mode: bool,
    /// The performance overlay is on (Android's `checkbox_enable_perf_overlay`), showing
    /// `overlay_mode` in the `overlay_position` corner. The stream menu and its shortcut change
    /// these and keep them.
    pub overlay: bool,
    pub overlay_mode: OverlayMode,
    pub overlay_position: OverlayCorner,
    /// The performance overlay's size in percent of its full text size: one of
    /// `nightjar_policy::overlay::OVERLAY_SIZE_STEPS`, or 0 for Automatic (`SizeOn` there, Android's
    /// `performance_overlay_size`).
    pub overlay_size: u32,
    /// How opaque the performance overlay's panel is, in percent (`nightjar_policy::overlay::OPACITY`,
    /// Android's `performance_overlay_panel_opacity`): 100 is solid. Up to 8.1.1 `overlay_opacity` was
    /// a share of the panel's own 80 %.
    pub overlay_panel_opacity: u32,
    /// The values Compact shows, bits of `nightjar_policy::overlay::METRICS` as Android's
    /// `performance_overlay_metrics_mask` has them.
    pub compact_overlay_metrics: u32,
    /// Append this device's battery percentage and local clock time to the compact performance overlay.
    pub compact_overlay_device_info: bool,
    pub mouse_mode: MouseMode,
    /// In Automatic mouse mode, capture the mouse while dragging with the right button.
    pub right_drag_camera: bool,
    pub mouse_speed: u32,
    /// How far the PC scrolls for a wheel turn or a trackpad's swipe, in percent (1 to 300).
    pub scroll_speed: u32,
    pub mouse_nav_buttons: bool,
    /// A touchpad's fingers go to a PC that takes touchpad contacts (Foundation Sunshine,
    /// Rubylight) instead of the pointer the system makes of them: Raw Input on Windows, evdev
    /// on Linux, the trackpad's touches on macOS.
    pub native_touchpad: bool,
    /// macOS only. While sending native contacts with a captured mouse, ask macOS to leave
    /// trackpad swipes to the PC. Never takes effect without a compatible PC.
    pub exclusive_trackpad: bool,
    pub right_alt_as_meta: bool,
    /// macOS only: what the Command key sends during a stream (`Default`: Windows key when Send
    /// system keys is on, otherwise stays with this Mac; `Ctrl`: Ctrl so copy, paste and undo match
    /// macOS habits).
    pub macos_command_key: MacCommandKey,
    /// macOS only: swap Command (`LGUI`/`RGUI`) with Alt (`LALT`/`RALT`) so Command sends Alt and
    /// Option sends the Windows key (when Send system keys is enabled).
    pub swap_macos_modifiers: bool,
    /// macOS only: a mouse wheel turned while Shift is held reaches the PC as the vertical turn
    /// it was, not as the sideways one macOS makes of it.
    pub shift_wheel_vertical: bool,
    /// macOS only: a game's relative mouse motion is what the mouse itself reported, without the
    /// tracking speed and pointer acceleration macOS applies to it.
    pub raw_mouse: bool,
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
    /// "Gyro button": the button that lets a gyro through (Android's `list_gyro_button`).
    pub gyro_button: nightjar_policy::controller::gyro_button::GyroButton,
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
    /// "Remote use": what the Siri Remote is to the PC in every new stream on an Apple TV. The
    /// Control Center's mouse switch changes only the running stream.
    pub siri_remote_use: nightjar_policy::siri_remote::Use,
    /// Hold Start (or Guide, 400 ms) 8-sector radial quick wheel. Off by default so Hold-Start
    /// controller mouse mode (750 ms) is preserved unless opted in.
    pub gamepad_radial_wheel: bool,
    /// Which controller button opens the radial wheel when held (`Start` [default] or `Guide`).
    pub gamepad_radial_wheel_button: nightjar_policy::radial_wheel::HoldButton,
    /// What sits in the wheel's 8 places (`nightjar_policy::wheel_slots::Wheel`), for every PC and
    /// game alike. Empty is the usual wheel.
    pub radial_wheel_slots: String,
    /// User-defined controller button combinations (`nightjar_policy::controller::pad_combo::PadCombos`),
    /// for every PC and game alike. Empty by default (no combinations, zero input delay).
    pub controller_button_combos: String,
    /// First-page layout and ordered pins. Empty follows the automatic row.
    pub control_center_favorites: String,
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
    /// "Vibration": `Off` stops all rumble, trigger rumble and waveform haptics; the other
    /// curves reshape the host's motor levels (`nightjar_policy::rumble`, Android's `list_rumble_feel`).
    pub rumble_feel: nightjar_policy::rumble::RumbleFeel,
    /// Keep sending controller input while the window is in the background.
    pub background_controllers: bool,
    /// Linux: the Steam and Quick Access buttons stay with this device's Steam and never reach the
    /// PC. `NIGHTJAR_LOCAL_STEAM_BUTTONS` wins over it.
    pub local_steam_buttons: bool,
    /// Started through Steam: Steam uses the streamed game's controller layout instead of
    /// Nightjar's (`nightjar_policy::steam_layout`).
    pub steam_game_layout: bool,
    /// Whether Nightjar reads a Steam Controller (2026) itself ([`SteamControllerDirect`]); for the
    /// whole app. `NIGHTJAR_SC26_HID` wins over it.
    pub steam_controller_direct: SteamControllerDirect,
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
    /// Whether Nightjar asks AMD's Linux Mesa drivers for low-latency VCN decoding
    /// (`lowlatencydec`); for the whole app, read at start before Mesa loads.
    pub amd_low_latency_decode: AmdLowLatencyDecode,
    /// Linux desktops with AMD graphics: hold the GPU at its standard clocks during a stream that
    /// gains from it (`stream::gpu_clocks::hold`). `NIGHTJAR_AMD_STABLE_CLOCKS` wins over it.
    pub amd_stable_clocks: bool,
    pub microphone: bool,
    /// Echo cancellation on the microphone (`stream::microphone`), automatic by default.
    pub mic_echo_cancel: MicEcho,
    /// "Microphone gain" in percent, applied before the microphone is encoded (Android's
    /// `seekbar_mic_gain`, 25-400 in steps of 5). 100 by default: unchanged.
    pub mic_gain: u32,
    /// Preferred SDL recording device name; empty uses the OS default microphone.
    pub mic_input_device: String,
    /// macOS only: 1-based input channel on a multi-input microphone, or `0` for Automatic
    /// (which excludes inputs labelled as loopback).
    pub mic_input_channel: u32,
    /// "Noise suppression" on the microphone (Android's `checkbox_mic_noise_suppression`):
    /// WebRTC's noise suppressor before Opus (`stream::mic_dsp`), or the Windows voice DSP's own
    /// with echo cancellation. On by default, as on Android and as that DSP already runs it.
    pub mic_noise_suppression: bool,
    /// "Automatic gain" on the microphone (Android's `checkbox_mic_auto_gain`): WebRTC's AGC2
    /// adaptive digital gain before Opus (`stream::mic_dsp`). Off by default.
    pub mic_auto_gain: bool,
    /// "Wait through network dropouts": one of `nightjar_policy::recovery::NETWORK_GRACE_CHOICES_S`
    /// in ms, or Off (anything up to the connection's own timeout; 3 s by default).
    pub network_grace_ms: u32,
    /// "Hide connection warnings": suppresses automatic in-stream and post-stream warnings,
    /// hints, and stutter popups (Android's `checkbox_disable_warnings`). On by default; manual
    /// Stream Doctor in the Control Center remains available on demand.
    pub hide_connection_warnings: bool,
    /// Desktop-only: the command line run on this computer just before a stream starts, as typed
    /// with the player's own rights. Empty means none. Per-PC and per-game layers win as a whole.
    pub client_command_start: String,
    /// Desktop-only: the command line run on this computer when a stream ends for good. Empty
    /// means none; reconnects and resolution changes do not run it.
    pub client_command_end: String,
    /// Desktop-only: whether the launch waits up to 10 seconds for `client_command_start`.
    pub client_command_wait: bool,
    /// "Stream tips": keeps a small summary of each stream on this device and suggests a setting
    /// that did better here (`crate::tips`). Off deletes the summaries.
    pub stream_tips: bool,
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
    /// Nightjar Root only: a larger receive buffer and protection from the TV's memory killer.
    /// Nothing else reads it, so it can be on by default everywhere.
    pub webos_root_tune: bool,
    /// Keep Wi-Fi awake (Android's `checkbox_wifi_keepawake`): on Wi-Fi with a Rubylight PC that
    /// offers it, asks the host to send tiny 4-byte keep-awake datagrams during silent video gaps
    /// so aggressive Wi-Fi power saving does not batch frames into stutters. Off by default.
    pub wifi_keepawake: bool,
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
    /// This stream offers no USB devices: a second screen's and an audio-only one. The PC decides
    /// for all others (`Feature::UsbForwarding`). Never saved.
    #[serde(skip)]
    pub no_usb_devices: bool,
    /// Ask once per model whether to use a wheel, a stick or the like on the PC when it is plugged in.
    pub usb_ask: bool,
    /// Attach the saved Automatic list during this stream. Turning it off leaves manual USB available.
    pub usb_auto_forwarding: bool,
    /// The USB devices (vendor:product, `usb::auto_key`) attached to the PC whenever they are
    /// plugged in during a stream; ticked per device in the stream controls. Empty by default.
    pub usb_auto: Vec<String>,
    /// USB devices (vendor:product, `usb::auto_key`) hidden from the stream controls and never
    /// offered or auto-forwarded (e.g. built-in cameras or network adapters, nightjar#369).
    pub usb_ignored: Vec<String>,
    /// Clipboard sync: what is copied here goes on the PC's clipboard and the PC's copies come
    /// here, as text, with a Rubylight PC that allows this device its clipboard (0x5508,
    /// stream/clipboard_sync.rs). Off by default.
    pub clipboard_sync: bool,
    /// "Keyboard follows text fields" (Android's `checkbox_keyboard_follows_text_fields`): a PC that
    /// reports its text fields (0x553B) is asked to, so the on-screen keyboard opens and closes
    /// with them where SDL has one (stream/text_field.rs). On by default.
    pub keyboard_follows_text_fields: bool,
    /// The groups of keys the on-screen PC keyboard shows (Android's `checkbox_pc_keyboard_*`); its
    /// header changes them during a stream too.
    pub pc_keyboard_function_keys: bool,
    pub pc_keyboard_number_row: bool,
    pub pc_keyboard_navigation_keys: bool,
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
    /// Motion cover (Android's `checkbox_motion_cover`): with a PC that offers it, the last whole
    /// picture keeps moving with the game's camera while the next ones are missing
    /// (`nightjar_core::motion_cover`). Off by default.
    pub motion_cover: bool,
    /// Frame generation on this device (Android's `list_frame_generation`): the screen's refreshes
    /// between two pictures of the stream show predicted ones (`stream::frame_gen`), and how their
    /// motion is found. Off by default.
    pub frame_generation: FrameGeneration,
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
    /// iPhone and iPad: the games show in the device's own search. Apple TV: the last played ones
    /// show on the Top Shelf (`nightjar_policy::games_outside`;
    /// Android's `checkbox_games_outside`). Without effect while a PIN lock is on.
    pub games_outside: bool,
    /// iPhone Duo open: the launcher's side bar stands at the right edge, not the left.
    pub duo_rail_right: bool,
    /// What Home's rows and All games sort by, and which way.
    pub home_sort: HomeSort,
    pub home_order: HomeOrder,
    /// Settings' "More settings" fold, as the user last chose it (Android keeps it the same way): no
    /// setting, so no row, reset, profile or per-PC or per-game value has it. A search or a link
    /// that opens the fold for a section behind it does not change it.
    pub settings_more_open: bool,
    /// Per-section "More … settings" folds the user left expanded (English section names), kept
    /// across restarts as Android's `SettingsScreenState` remembers them (`nightjar#422`). No
    /// setting, so no row, reset, profile or per-PC or per-game override carries it.
    pub settings_more_sections: Vec<String>,
    /// The PC the "Everything is ready" card is about, offered once after the first pairing and
    /// cleared when dismissed or by the first stream. No setting, as `settings_more_open`.
    pub setup_card_host: Option<u64>,
    /// The card was offered on this install: it never comes back, even after every PC is unpaired.
    pub setup_card_seen: bool,
    /// The first run's offer to use Moonlight's PCs was answered: it stays away, and Add PC still
    /// has it. No setting, as `settings_more_open`.
    pub moonlight_offer_seen: bool,
    /// How long an invited browser's visit may last, as last chosen: one of `nightjar-policy`'s
    /// `workstation::browser::VISIT_CHOICES`, anything else means its default. No setting, as
    /// `settings_more_open`.
    pub work_browser_seconds: u32,
    /// The Control Center was opened once on this device: the connecting screen stops saying how.
    pub control_center_opened: bool,
    /// The first game said how to get to the Control Center and out: no other one does.
    pub menu_hint_shown: bool,
    /// macOS: "Don't show this again" was chosen on the Steam Controller's Input Monitoring help, so
    /// it no longer opens by itself. Settings → Controller still shows it and turns it back on. No
    /// setting, as `settings_more_open`.
    pub input_monitoring_help_hidden: bool,
    /// Offer a one-click return to FFmpeg on the first stream decoded natively.
    pub native_decoders_note: bool,
    /// Frame pacing was Low latency when Balanced became the default (Windows), and nothing says
    /// whether that was a choice: the launcher asks once, and either answer clears this for good.
    pub balanced_pacing_notice: bool,
    /// The launcher's size in percent: one of [`UI_ZOOM_STEPS`], or 0 for Auto, which follows the
    /// screen's height (`nightjar-desktop-ui`'s `ui::viewport_scale`). Not a per-PC or per-game override.
    pub ui_zoom: u32,
    /// The in-stream Control Center's size in percent: one of [`CONTROL_CENTER_SCALE_STEPS`], or 0
    /// for Auto, which follows `ui_zoom`. Does not scale the stream or launcher. Not a per-PC or
    /// per-game override.
    pub control_center_scale: u32,
    /// Brighter text, black surfaces and thicker outlines and focus rings.
    pub high_contrast: bool,
    /// Show the featured game's hero artwork and ambient backdrop behind Home (Android's
    /// `checkbox_home_artwork`). Does not affect tile covers or game detail pages.
    pub home_artwork: bool,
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
    /// "Beta releases" (Android's `checkbox_beta_releases`): the update check offers pre-releases
    /// too. Off by default.
    pub beta_releases: bool,
    /// Desktop-only: act as a wake relay on this local network so paired devices away from home
    /// can wake PCs on this LAN. Off by default; paused while streaming.
    pub wake_relay: bool,
    /// Desktop-only: hide Nightjar to the system tray when closing the window instead of quitting,
    /// keeping background features like the LAN wake relay running. Off by default.
    pub minimize_to_tray: bool,
    /// Desktop-only: confine the mouse cursor to the stream video rectangle while focused in
    /// windowed or multi-monitor play. Releases on Alt+Tab, Control Center, or when the mouse is freed.
    pub pointer_region_lock: bool,
    /// Desktop-only: disable controller navigation of the launcher UI while preserving full
    /// in-stream gamepad passthrough. Off by default.
    pub disable_ui_gamepad: bool,
    /// Show a draggable translucent ruby button inside the stream window to open the Control
    /// Center on tap or click. Defaults on on iOS; auto-hides in desktop Captured mouse mode.
    pub floating_stream_button: bool,
    /// Touch shortcuts and Pencil actions, absent until configured in this settings layer.
    pub shortcut_panel: Option<Box<nightjar_policy::shortcut_panel::Panel>>,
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
    /// Keep a separate touch layout below the picture where it fits.
    pub osc_below: bool,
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
    /// iPhone and iPad: a stream shows on a connected monitor or TV, and the device is its touchpad.
    pub external_display: bool,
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
    /// The nits of an HDR picture shown as normal white on iPhone and iPad; lower is brighter.
    pub hdr_white_nits: u32,
    /// Use the device's built-in gyroscope and accelerometer when the gamepad lacks motion sensors.
    pub gamepad_motion_fallback: bool,
    /// Allow Bluetooth HFP microphone routing on mobile (may lower Bluetooth audio quality).
    pub mic_allow_bluetooth: bool,
    /// Workstation keyboard shortcut routing (`local`, `remote`, or `smart`).
    pub work_shortcut_mode: WorkShortcutMode,
    /// Desktop-only. A local assistant can ask for one session at a time.
    pub mcp_allow_requests: bool,
    /// Migration data for this installation only, never an override or user-editable setting.
    #[serde(skip_serializing_if = "AssistantSafety::is_default")]
    pub assistant_safety: AssistantSafety,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(default)]
pub struct AssistantSafety {
    pub cooldown_ms: u32,
    pub rate: u32,
    /// Bits for a single former switch and for approval having been off.
    pub notice: u8,
}

impl Default for AssistantSafety {
    fn default() -> Self {
        Self {
            cooldown_ms: 5000,
            rate: 10,
            notice: 0,
        }
    }
}

impl AssistantSafety {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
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

/// iPhone Duo: offered right after Native there, and what it starts with. As wide as the open
/// screen, and low enough that a maximised window's close sign clears the round corner when Fit draws
/// it pixel for pixel; under Native the corner hides most of it. Only the picture's outermost corners
/// are still cut.
pub const DUO_RESOLUTION: (u32, u32) = (2670, 1808);

/// The bitrate an iPhone Duo starts with.
pub const DUO_BITRATE_KBPS: u32 = 80_000;

impl Settings {
    /// The Mac's raw reports arrive separately from SDL's button events.
    /// They cannot be split reliably at the release of a camera drag.
    pub fn camera_drag_available(&self, macos: bool) -> bool {
        !(macos && self.raw_mouse)
    }

    /// Whether frame generation is on but rests because of a lowest-delay pacing. With `vrr`, as far
    /// as the display is known to have it, the pacing setting is not in charge.
    pub fn frame_generation_rests(&self, vrr: bool) -> bool {
        self.frame_generation.on() && !vrr && !self.frame_pacing.forces_vsync()
    }

    /// The pacing frame generation works with, picked by the player in one go.
    pub fn pace_for_frame_generation(&mut self) {
        self.frame_pacing = FramePacing::Balanced;
        self.vsync = true;
    }

    /// What a new install starts with on an iPhone Duo instead of the usual defaults; an install
    /// that has settings keeps them. Multi-touch, the glass being the size of a small tablet's. The
    /// keyboard stays down when a text field on the PC takes the focus, as it covers half of the
    /// picture; the Control Center opens it. The picture has the size made for the open screen
    /// ([`DUO_RESOLUTION`]) at [`DUO_BITRATE_KBPS`].
    pub fn start_on_duo(&mut self) {
        self.touch_mode = nightjar_policy::touch_modes::TouchMode::MultiTouch;
        self.keyboard_follows_text_fields = false;
        (self.width, self.height) = DUO_RESOLUTION;
        self.bitrate_kbps = DUO_BITRATE_KBPS;
    }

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
            (
                self.upscaling.is_shader() || self.upscaling == Upscaling::Ai,
                "upscaling",
            ),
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

    /// Builds the fail-closed MCP computer-use guardrail configuration from these settings.
    pub fn mcp_guard_config(&self) -> rubylight_native_api::mcp_ipc::AgentGuardConfig {
        rubylight_native_api::mcp_ipc::AgentGuardConfig {
            enabled: self.mcp_allow_requests,
            require_session_approval: true,
            human_takeover_cooldown_ms: u64::from(
                self.assistant_safety.cooldown_ms.clamp(5000, 60_000),
            ),
            max_actions_per_sec: self.assistant_safety.rate.clamp(1, 10),
            prefer_spectator_virtual_display: true,
            ..Default::default()
        }
    }
}

/// The settings page's name for what [`Settings::gpu_need`] found, for a refusal to translate.
pub fn gpu_need_label(need: &'static str) -> &'static str {
    match need {
        "packed full chroma" => en("4:4:4 full color"),
        "upscaling" => en("Upscaling"),
        "4:4:4" => en("4:4:4 full color"),
        "10-bit SDR" => en("10-bit SDR color"),
        "color LUT" => en("3D LUT color calibration"),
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
    pub const DEFAULT: &str = en("Default");
    pub const MOUSE: &str = en("Mouse");
    pub const TV_REMOTE_MODE: &str = en("TV remote mode");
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
    pub const SHORT: &str = en("Short");
    pub const NORMAL: &str = en("Normal");
    pub const STRONG: &str = en("Strong");
    pub const SUBTLE: &str = en("Subtle");
    pub const ULTRA_LOW_LATENCY: &str = en("Ultra low latency");
    pub const LOW_LATENCY: &str = en("Low latency");
    pub const BALANCED: &str = en("Balanced");
    pub const BALANCED_FPS_LIMIT: &str = en("Balanced with a frame rate limit");
    pub const SMOOTHEST_VIDEO: &str = en("Smoothest video (more delay)");
    pub const ON: &str = en("On");
    pub const OFF: &str = en("Off");
    pub const NIGHTJARS_OWN: &str = en("Nightjar’s own");
    pub const GRAPHICS_CHIPS_OWN: &str = en("Graphics chip’s own");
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
    pub const WORK_SHORTCUT_SMART: &str = en("Smart");
    pub const WORK_SHORTCUT_LOCAL: &str = en("Local");
    pub const WORK_SHORTCUT_REMOTE: &str = en("Remote");
    pub const WINDOWS_KEY: &str = en("Windows key");
    pub const CTRL: &str = en("Ctrl");
}

#[cfg(test)]
mod tests;
