//! Settings opens on Quick settings, grouping everyday choices by what they change.
//! The list of sections sits beside the rows; on a narrow window it comes first and leads to a page per
//! section (`narrow`). Each section shows its main rows first, as
//! Android's `settings_tiers.xml` lists them, then a "More settings" fold over the
//! rest in their groups. A row shows its value; its one-line hint shows while the pointer is over
//! it or focus is in it. A row that another setting or this device rules out is not drawn. A search
//! finds rows in every section, folded or not, and "Customized only" lists those changed from their
//! defaults. A PC's, game's or profile's settings show the same
//! rows, where an edit or Keep this value stores a choice for that layer.

use super::*;
use crate::config::FramePacing;
use nightjar_policy::choices::{
    BackButton, BitrateMode, LowerBitrate, Roaming, SoundDestination, SystemKeys,
};
use nightjar_policy::controllers::Controllers;
use nightjar_policy::open_play::StartScreen;
use nightjar_policy::presets::{self, Preset, TvPreset};
use nightjar_policy::settings_search::{self, Query};
use nightjar_policy::simple_profile as simple;
use nightjar_policy::stream_menu::{Hotkey, NO_TILE};

mod essentials;
mod shortcut_pages;
pub(super) mod shortcut_panel;
pub use choices::{sound_destination_name, sound_destination_segments};
use essentials::QUICK_SETTINGS;
pub(super) use preset_cards::own_key;
pub(super) use shortcut_pages::{RowAct, more_button};

pub(super) const STREAM_RESET_LINK: &str = "stream-reset-link";
pub(super) const COLOR_LUT_LINK: &str = "color-lut-link";
pub(super) const CONNECTION_TEST_LINK: &str = "connection-test-link";
pub(super) const PACE_TEST_LINK: &str = "pace-test-link";
/// The field for the player's SteamGridDB key, which "Choose picture" leads to.
pub(super) const COVER_KEY_LINK: &str = "cover-key-link";

/// Quick settings has its own simple choices and borrows rows from the full sections below.
pub(super) const SETTINGS_SECTIONS: [&str; SECTION_COUNT] = [
    QUICK_SETTINGS,
    en("Video"),
    en("Display & image"),
    en("Controller"),
    en("Mouse & keyboard"),
    en("Audio"),
    en("Streaming"),
    en("App"),
    en("AI assistant"),
    en("Expert"),
    en("Debug"),
];
/// How many sections there are; Controller is the controller editor, every controller setting in one place.
pub(super) const SECTION_COUNT: usize = 11;

/// The sections the list always shows, simple first; "More settings" unfolds Profiles and the
/// other sections under them, as Android's overview does (`StreamSettings.RAIL_FOLDED`). A PC's,
/// game's or profile's settings list every section they have: they are the detail already.
pub(super) const RAIL_MAIN: [&str; 6] = [
    QUICK_SETTINGS,
    en("Controller"),
    en("Mouse & keyboard"),
    en("Audio"),
    en("App"),
    en("AI assistant"),
];

/// Whether this section's entry sits behind "More settings" on the main settings. An Apple TV
/// lists every section: a fold is one more stop for the remote, and its few sections fit.
pub(super) fn rail_folded(section: &str) -> bool {
    !cfg!(target_os = "tvos") && !RAIL_MAIN.contains(&section)
}

/// Shared default [`Settings`] instance so per-frame settings rendering and diff checks never
/// rebuild the 140-field struct.
pub(super) fn default_settings(webos: bool) -> &'static Settings {
    if webos {
        static TV: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
        return TV.get_or_init(|| Settings {
            phase_lock: false,
            ..Settings::default()
        });
    }
    static DEFAULTS: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
    DEFAULTS.get_or_init(Settings::default)
}

/// Whether a Debug setting is not at its default: the section then shows without "Show debug
/// settings", so a changed diagnostic is never out of sight.
pub(super) fn debug_changed(s: &Settings) -> bool {
    let defaults = default_settings(false);
    SECTION_KEYS[section_index(en("Debug"))]
        .iter()
        .flat_map(|keys| keys.iter())
        .any(|key| s.field_differs(defaults, key))
}

/// Whether the list of sections shows Debug: asked for with "Show debug settings", a Debug setting
/// is changed, the layer being edited (a PC's, game's or profile's) sets one, or PyroWave is the
/// codec, whose decoder is chosen there and named by the advice of a start it stopped.
pub(super) fn debug_listed(s: &Settings, layer: Option<&Overrides>) -> bool {
    s.show_debug_settings
        || s.codec.is_pyrowave()
        || debug_changed(s)
        || layer.is_some_and(|layer| {
            SECTION_KEYS[section_index(en("Debug"))]
                .iter()
                .any(|keys| layer.has(keys))
        })
}

/// Every setting row's keys, by section, in the order the page draws them with every fold open;
/// the first key names the row. Rows that show only with another setting (Custom resolution,
/// Bitrate, the controller mouse's options) share their keys or are listed where they show. Action
/// rows (a page, a test) store nothing and are not listed. A test keeps this equal to what the
/// page draws.
pub(super) const SECTION_KEYS: [&[&[&str]]; SECTION_COUNT] = [
    &[&["simple_smoothness"], &["simple_picture"], &["simple_hdr"]],
    &[
        &["width", "height", "native_scale"],
        &["fps"],
        &["bitrate_kbps", "lower_bitrate"],
        &["hdr"],
        &["hdr_screen_switch"],
        &["hdr_max_brightness"],
        &["hdr_white_nits"],
        &["mobile_bitrate_kbps"],
        &["frame_warp"],
        &["motion_cover"],
        &["frame_generation"],
        &["adaptive_quality"],
        &["quality_min_short_edge"],
        &["quality_min_fps"],
        &["hdr_desktop_brightness"],
        &["rtx_hdr"],
        &["rtx_video"],
    ],
    &[
        &["window_mode"],
        &["video_scaling"],
        &["stream_orientation"],
        &["safe_area_fit"],
        &["flip_screen"],
        &["external_display"],
        &["screen_timeout_minutes"],
        &["vrr", "vrr_tear_free"],
        &["mac_vrr_awake_core"],
        &["frame_pacing"],
        &["vsync"],
        &["fractional_vsync"],
        &["phase_lock"],
        &["upscaling"],
        &["upscale_sharpness"],
        &["align_video_top"],
        &["full_range"],
        &["host_display", "virtual_display"],
        &["virtual_display_scale"],
        &["virtual_display_dpi"],
    ],
    // Controller, the controller editor: its main rows, then Controller
    // shortcuts, Controllers, Control Center and USB.
    &[
        &["controllers", "multi_controller"],
        &["siri_remote_use"],
        &["rumble_feel"],
        &["gamepad_menu_combo"],
        &["guide_hold_ms"],
        &["back_opens_menu", "back_as_guide"],
        &["gamepad_quit_combo"],
        &["controller_mouse"],
        &["analog_scrolling"],
        &["mouse_fixed_step"],
        &["mouse_emulation_sensitivity"],
        &["gamepad_radial_wheel"],
        &["gamepad_radial_wheel_button"],
        &["radial_wheel_slots"],
        &["controller_button_combos"],
        &["stream_menu_buttons"],
        &["show_onscreen_controls"],
        &["osc_below"],
        &["osc_auto_hide"],
        &["osc_only_l3_r3"],
        &["osc_opacity"],
        &["osc_scale"],
        &["osc_stick_mode"],
        &["osc_haptics"],
        &["device_haptics_fallback"],
        &["gamepad_motion_fallback"],
        &["emulated_controller"],
        &["deadzone"],
        &["stick_outer_deadzone"],
        &["trigger_deadzone"],
        &["controller_motion"],
        &["gyro_button"],
        &["swap_face_buttons"],
        &["gamepad_touchpad_as_mouse"],
        &["background_controllers"],
        &["local_steam_buttons"],
        &["steam_game_layout"],
        &["steam_controller_direct"],
        &["disable_ui_gamepad"],
        &["control_center_favorites"],
        &["control_center_scale"],
        &["controller_audio"],
        &["usb_ask"],
        &["usb_auto_forwarding"],
    ],
    // Mouse & keyboard: pointer, touchpad and keyboard rows.
    &[
        &["touch_mode"],
        &["shortcut_panel"],
        &["three_finger_tap"],
        &["four_finger_tap"],
        &["pinch_to_zoom"],
        &["mouse_mode"],
        &["right_drag_camera"],
        &["pointer_region_lock"],
        &["mouse_speed"],
        &["scroll_speed"],
        &["mouse_nav_buttons"],
        &["native_touchpad", "exclusive_trackpad"],
        &["keyboard_follows_text_fields"],
        &["clipboard_sync"],
        &["capture_system_keys", "system_keys_fullscreen_only"],
        &["right_alt_as_meta"],
        &["work_shortcut_mode"],
        &["pc_keyboard_function_keys"],
        &["pc_keyboard_number_row"],
        &["pc_keyboard_navigation_keys"],
        &["macos_command_key"],
        &["swap_macos_modifiers"],
        &["shift_wheel_vertical"],
        &["raw_mouse"],
    ],
    &[
        &["audio"],
        &["spatial_sound"],
        &["play_audio_on_host", "mute_audio"],
        &["microphone"],
        &["mic_input_device"],
        &["mic_input_channel"],
        &["mic_allow_bluetooth"],
        &["mic_echo_cancel"],
        &["mic_noise_suppression"],
        &["mic_auto_gain"],
        &["mic_gain"],
        &["audio_haptics"],
        &["audio_haptics_scene"],
        &["audio_haptics_target"],
        &["audio_haptics_intensity"],
        &["audio_output_device"],
        &["mute_on_focus_loss"],
        &["audio_passthrough"],
        &["sound_quality"],
        &["sound_buffer"],
        &["sound_period"],
    ],
    &[
        &["overlay", "overlay_mode"],
        &["webos_root_tune"],
        &["webos_game_mode"],
        &["client_command_start"],
        &["client_command_end"],
        &["client_command_wait"],
        &["auto_reconnect"],
        &["client_roaming", "roaming_metered"],
        &["network_grace_ms"],
        &["jumbo_frames"],
        &["wifi_keepawake"],
        &["internet_play"],
        &["wake_on_lan"],
        &["hide_connection_warnings"],
        &["stream_tips"],
        &["overlay_position"],
        &["overlay_size"],
        &["overlay_panel_opacity"],
        &["compact_overlay_metrics"],
        &["compact_overlay_device_info"],
        &["floating_stream_button"],
        &["dual_screen"],
        &["second_screen_width", "second_screen_height"],
        &["input_only_any_host"],
        &["wake_relay"],
    ],
    &[
        &["theme"],
        &["language"],
        &["open_on_start", "console_home"],
        &["quick_resume"],
        &["ui_sounds"],
        &["check_updates"],
        &["beta_releases"],
        &["windowed_launcher"],
        &["minimize_to_tray"],
        &["home_card_size"],
        &["home_artwork"],
        &["games_outside"],
        &["duo_rail_right"],
        &["show_debug_settings"],
        &["ui_zoom"],
        &["high_contrast"],
        &["reduce_motion"],
    ],
    &[&["mcp_allow_requests"]],
    &[
        &["codec"],
        &["graphics_card"],
        &["renderer"],
        &["hdr_format"],
        &["prefer_yuv444"],
        &["sdr_10bit"],
        &["native_decoding"],
        &["display_output"],
        &["amd_low_latency_decode"],
        &["amd_stable_clocks"],
    ],
    &[&["error_correction"], &["pyrowave_decoder"], &["decoder"]],
];

/// The Resolution menu after Native: Android's 16:9 sizes with common PC and laptop ones, then
/// 16:10, then ultrawide. Custom… takes any other size.
pub(super) const RESOLUTIONS: [(u32, u32); 15] = [
    (640, 360),
    (854, 480),
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    (1280, 800),
    (1920, 1200),
    (2560, 1600),
    (3840, 2400),
    (2560, 1080),
    (3440, 1440),
    (5120, 1440),
];

pub(super) use crate::config::DUO_RESOLUTION;

/// The Second screen resolution menu after the screen's own size: Android's
/// `resolution_screen2_values`.
pub(super) const SECOND_SCREEN_RESOLUTIONS: [(u32, u32); 6] = [
    (640, 360),
    (854, 480),
    (1280, 720),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

/// The Frame rate menu after Display: Android's 30-120 and common monitor rates. Custom… takes
/// any rate in `CUSTOM_FPS`, as the stream menu's rate does.
pub(super) const FRAME_RATES: [u32; 7] = [30, 60, 90, 120, 144, 165, 240];
pub(super) const CUSTOM_FPS: std::ops::RangeInclusive<u32> = 10..=500;

/// Bitrate on mobile data's choices in kbps, Off first: Android's `mobile_bitrate_values`. It is
/// the profiles' `mobile_limit_kbps`, which the Profiles page sets to any value too.
pub(super) const MOBILE_BITRATES_KBPS: [u32; 8] =
    [0, 3_000, 5_000, 10_000, 15_000, 20_000, 30_000, 50_000];

/// The page lays the section list beside the rows from this width on; below it, the list is a page of its own.
const SIDE_LIST_FROM: f32 = 860.0;
/// The section list's width; narrower on an Apple TV, whose 960 dp canvas keeps it beside the rows.
const SIDE_LIST_W: f32 = if cfg!(target_os = "tvos") {
    208.0
} else {
    240.0
};
/// Between the section list and the rows.
const SIDE_LIST_GAP: f32 = if cfg!(target_os = "tvos") {
    space::XL
} else {
    56.0
};
/// The section list's inner margin: on an Apple TV room for the focus ring (6 out from an item)
/// inside the list's edge.
const SIDE_INSET: f32 = if cfg!(target_os = "tvos") { 12.0 } else { 0.0 };
const SIDE_ITEM_H: f32 = if cfg!(target_os = "tvos") { 72.0 } else { 48.0 };
/// The PC list in a test's row.
const TEST_PC_W: f32 = 150.0;

mod advanced_sections;
pub(super) mod assist_card;
mod bitrate;
mod choices;
mod controller_card;
pub(super) mod controller_section;
mod controls_sections;
mod finger_tap_rows;
pub(in crate::ui) mod ios;
mod narrow;
mod pacing_stops;
mod pointer_pad;
mod preset_cards;
mod private_networks;
mod profile_values;
mod profiles;
mod row;
mod rows;
#[cfg(test)]
pub(in crate::ui) use controls_sections::{draw_mac_rows_preview, mic_input_channel_label};
#[cfg(test)]
pub(in crate::ui) use video_sections::{draw_mac_vrr_rows_preview, mac_vrr_needs_own_space};
mod scope;
mod tv;
mod video_sections;
mod view;
mod wheel_places;
mod widgets;

/// The codec name a TV shows for a PyroWave saved on another device, for the tests.
#[cfg(test)]
pub(super) fn tv_codec_name_for_test(codec: crate::config::CodecPreference) -> String {
    video_sections::tv_codec_name(codec)
}

/// The TV's note under Send system keys, for the tests.
#[cfg(test)]
pub(super) fn system_keys_note_for_test() -> &'static str {
    tv::system_keys_note()
}

use super::settings_previews::{self, Mark, Picture};
#[cfg(test)]
pub(crate) use choices::closest_fullscreen_mode;
pub use choices::{
    DISPLAY_CHOICES, FullscreenMode, overlay_metrics_list, overlay_size_list, pick_display_choice,
};
pub(super) use choices::{
    PresetCard, Preview, VrrChoice, apply_preset, codec_name, controller_source, display_choice,
    display_choice_name, display_scale_gate, display_scale_name, emulated_controller_name,
    enhancement_name, error_correction_name, fractional_vsync_applies,
    fractional_vsync_display_reason, hdr_format_name, host_display_name, overlay_metrics_name,
    overlay_size_name, preset_current, preset_key, preset_label, preset_section, reset_to_defaults,
    set_vrr_choice, sharp_color, video_driver, vrr_choice, vrr_tear_free_applies,
};
#[cfg(test)]
pub(super) use choices::{preset_value, vrr_choice_where};
#[cfg(test)]
pub(super) use profile_values::written_by;
#[cfg(test)]
pub(super) use rows::{
    ACTION_ROWS, ANDROID_KEYS, DESKTOP_MAIN, MAIN_KEYS, main_row, page_offers, value_text,
};
pub(super) use rows::{
    Rows, guide_hold_name, network_test_pc, set_start_screen, start_screen, test_pcs,
    value_text_for,
};
pub use tv::{decoder_falling_behind_warning, fall_behind_warning, stream_may_fall_behind};
pub(super) use view::SettingsView;
pub(crate) use view::{
    SimpleRow, simple_apply, simple_apply_row, simple_caps, simple_effective_hdr,
    simple_row_custom, simple_state,
};
#[cfg(test)]
pub(super) use widgets::DrawnRow;
pub(super) use widgets::setting_row;

use choices::{
    EMULATED_CONTROLLER_BASE, EMULATED_CONTROLLER_EXTENDED, NoResults, back_button_name,
    controllers_name, decoder_name, emulated_controller_matches, enhancement_choice,
    lower_bitrate_name, mouse_name, no_results, not_used_with, nothing_customized,
    offers_extended_emulated_controllers, picked_keys, roaming_name, scrolling_name,
    sharp_color_name, short_edge_name, system_keys_name, trackpad_name, video_position_name,
    vrr_choice_name, window_name,
};
use frame::Form;
use profile_values::ProfileValues;
use row::{LayerState, PreviewSlot, settings_row};
use rows::{
    audio_name, drawable_language_name, gyro_button_name, menu_combo_name, mobile_bitrate_name,
    network_grace_name, offline, reduce_motion_name, screen_timeout_name, start_screen_name,
    stream_menu_button, test_pc_choice,
};
#[cfg(test)]
use rows::{stream_menu_button_choice, stream_menu_button_name};
use view::{search_id, section_index, simple_picture_name};
pub(in crate::ui) use view::{simple_hdr_name, simple_smoothness_name};
#[cfg(test)]
use widgets::banner;
use widgets::{ListPlace, notice};

/// Up from the topmost of an open iPhone Duo's rows in view goes to the row above it that has scrolled
/// beneath the top bar: the bar would be nearer. `from` had the focus as the frame began with that key: a
/// number field takes the key out of the input though the focus still moves, and a row may have moved the
/// focus itself.
fn up_the_rows(ui: &Ui, rows: Rect, from: Option<Id>) {
    let Some(id) = from.filter(|&id| ui.memory(|m| m.has_focus(id))) else {
        return;
    };
    if egui::Popup::is_any_open(ui.ctx()) {
        return;
    }
    let bar_end = ui.clip_rect().top() + frame::page_top(ui.ctx());
    let above = ui.ctx().viewport(|v| {
        let drawn = &v.prev_pass.widgets;
        let in_rows = |r: Rect| r.center().x >= rows.left();
        let from = drawn
            .get(id)
            .filter(|w| w.layer_id == ui.layer_id() && in_rows(w.rect))?;
        let above = || {
            drawn.get_layer(from.layer_id).filter(|w| {
                w.enabled
                    && w.sense.is_focusable()
                    && w.rect.is_positive()
                    && in_rows(w.rect)
                    && w.rect.max.y <= from.rect.min.y
            })
        };
        let nearest = above().max_by(|a, b| a.rect.center().y.total_cmp(&b.rect.center().y))?;
        let aside = |r: Rect| (r.center().x - from.rect.center().x).abs();
        let next = above()
            .filter(|w| w.rect.y_range().contains(nearest.rect.center().y))
            .min_by(|a, b| aside(a.rect).total_cmp(&aside(b.rect)))?;
        // One in view right above is egui's to find.
        let right_above = next.rect.x_range().intersection(from.rect.x_range()).span() > 0.0;
        (next.rect.min.y < bar_end || !right_above).then_some(next.id)
    });
    if let Some(above) = above {
        ui.memory_mut(|m| {
            m.request_focus(above);
            m.move_focus(egui::FocusDirection::None);
        });
        ui.ctx().request_repaint();
    }
}

/// A title's line in the page heads' type, a little smaller where `width` is short of it.
fn title_line(ui: &Ui, words: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    let wanted = chrome::measure(ui, words, bold(text::LARGE_TITLE));
    let size = (text::LARGE_TITLE * width / wanted.max(1.0)).clamp(text::TITLE, text::LARGE_TITLE);
    let format = egui::TextFormat {
        font_id: bold(size),
        color: *ON_SURFACE,
        extra_letter_spacing: design_tokens::TYPE_LARGE_TITLE_TRACK,
        line_height: Some(design_tokens::TYPE_LARGE_TITLE_LINE),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(words.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// A page's title, for a screen reader too, at most `width` wide.
fn heading(ui: &mut Ui, words: &str, width: f32) {
    let title = title_line(ui, words, width);
    let (rect, _) = ui.allocate_exact_size(title.size(), Sense::hover());
    // A page can have two: the header's over a section's, or a search's under the page's.
    let said = ui.interact(rect, Id::unique(("page-title", words)), Sense::hover());
    said.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, words));
    ui.painter().galley(rect.min, title, *ON_SURFACE);
}

/// Borrowed state passed into the section-drawing submodules of [`Launcher::settings_rows`].
pub(super) struct SectionsCtx<'a, 'h> {
    pub(super) display: Display,
    pub(super) screen_keyboard: bool,
    /// The system keeps three- and four-finger touches for itself (Windows 11's own gestures).
    pub(super) taps_kept: bool,
    pub(super) wayland: bool,
    pub(super) layered: bool,
    /// The live overlay follows the launcher's zoom even in a scoped editor.
    pub(super) ui_zoom: u32,
    /// The controller remaps of the PC or game the page is for.
    pub(super) layers: &'a crate::controller_layers::MappingLayers,
    pub(super) open: &'static str,
    pub(super) vrr_capable: bool,
    pub(super) mobile_shown: bool,
    pub(super) jumbo_offered: bool,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) hires_offered: bool,
    pub(super) mobile_limit: u32,
    pub(super) connection_pcs: &'a [&'h Host],
    pub(super) pace_pcs: &'a [&'h Host],
    pub(super) open_game: &'a Option<String>,
    pub(super) custom_size_on: &'a mut Option<Screen>,
    pub(super) custom_fps_on: &'a mut Option<Screen>,
    pub(super) confirm_reset: &'a mut bool,
    pub(super) test_pc: &'a mut Option<u64>,
    pub(super) game_info_keys: &'a mut nightjar_policy::game_info::job::Keys,
    pub(super) show_steamgriddb: bool,
    pub(super) show_igdb: bool,
    pub(super) links: &'a mut Vec<(&'static str, Response)>,
    pub(super) reset_all: bool,
    pub(super) reset_stream: bool,
    pub(super) controller_test: &'a mut controller_studio::ControllerTest,
    /// The part of the controller chosen on its picture.
    pub(super) studio: &'a mut controller_studio::Chosen,
    pub(super) saved_shortcuts: &'a [nightjar_policy::shortcuts::Shortcut],
    pub(super) open_controllers: Option<bool>,
    pub(super) open_help: bool,
    /// Settings' Restart now, after a change to or from a Mac's Own Space.
    pub(super) restart: bool,
    pub(super) open_page: Option<Screen>,
    pub(super) jump_section: Option<(&'static str, Option<&'static str>)>,
    pub(super) open_hdr_calibration: bool,
    pub(super) hdr_calibration_summary: String,
    pub(super) open_color_lut: bool,
    pub(super) color_lut_summary: String,
    pub(super) probe_device: usize,
    pub(super) gpu_mode: bool,
    pub(super) ten_bit: bool,
    pub(super) auto_renderer: bool,
    pub(super) gpu_decoder_error: Option<String>,
    pub(super) fullscreen_modes: &'a [FullscreenMode],
    pub(super) hdr_display: bool,
    pub(super) hdr_switchable: bool,
    pub(super) hdr_display_probe: Option<fn() -> bool>,
    /// Optional confirmation toast emitted by an action inside a settings section.
    pub(super) toast: Option<String>,
    pub(super) hdr_probed: bool,
    pub(super) pin: &'a mut Option<crate::pin_ui::PinLock>,
    pub(super) sign_in: Option<bool>,
    pub(super) wake_relay: &'a WakeRelayView,
    pub(super) mcp_bridge_status: &'a McpBridgeStatus,
    pub(super) assist: &'a AssistView,
    pub(super) pad_rumble_support: &'a std::collections::BTreeMap<String, bool>,
    pub(super) update_status: &'a UpdateCheckStatus,
    pub(super) screen: Screen,
    pub(super) style: crate::glyphs::Style,
}

pub(super) fn run_gpu_probe(
    ui: &Ui,
    probe_device: usize,
    gpu_mode: bool,
    ten_bit: bool,
    auto_renderer: bool,
) -> Option<String> {
    if !gpu_mode {
        return None;
    }
    let probe =
        (crate::platform_hooks::hooks().pyrowave_probe)(probe_device, ten_bit, auto_renderer);
    if probe.is_none() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    probe.and_then(Result::err)
}

/// Whether `id` is a button with nothing the remote can go to left of it in its row, among `rows`.
fn first_of_row(ui: &Ui, id: Id, rows: Rect) -> bool {
    ui.ctx().viewport(|v| {
        let drawn = &v.prev_pass.widgets;
        let Some(from) = drawn.get(id).filter(|w| !w.sense.senses_drag()) else {
            return false;
        };
        !drawn.get_layer(from.layer_id).any(|w| {
            w.id != id
                && w.enabled
                && w.sense.is_focusable()
                && w.rect.is_positive()
                && w.rect.min.x < from.rect.min.x
                && rows.x_range().contains(w.rect.center().x)
                && w.rect.y_range().intersection(from.rect.y_range()).span() > 0.0
        })
    })
}

/// Down from the last of the rows or of the section list stays there: a TV's focus would cross over to the
/// other column, which is always in view beside it.
fn end_of_column(ui: &Ui, rows: Rect) {
    if egui::Popup::is_any_open(ui.ctx()) {
        return;
    }
    let Some(id) = ui.memory(|m| m.focused()) else {
        return;
    };
    let last = ui.ctx().viewport(|v| {
        let drawn = &v.prev_pass.widgets;
        let Some(from) = drawn.get(id).filter(|w| w.layer_id == ui.layer_id()) else {
            return false;
        };
        let in_rows = |r: Rect| r.center().x >= rows.left();
        !drawn.get_layer(from.layer_id).any(|w| {
            w.enabled
                && w.sense.is_focusable()
                && w.rect.is_positive()
                && in_rows(w.rect) == in_rows(from.rect)
                && w.rect.center().y > from.rect.center().y + 1.0
                && w.rect.max.y > from.rect.max.y
        })
    });
    if last
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
    {
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    }
}

/// Up in the section list goes to what stands above in it, also where that has scrolled out of sight: the
/// top bar would be nearer.
fn up_the_list(ui: &Ui, rows: Rect) {
    if egui::Popup::is_any_open(ui.ctx()) {
        return;
    }
    let Some(id) = ui.memory(|m| m.focused()) else {
        return;
    };
    let above = ui.ctx().viewport(|v| {
        let drawn = &v.prev_pass.widgets;
        let in_list = |r: Rect| r.center().x < rows.left();
        let from = drawn
            .get(id)
            .filter(|w| w.layer_id == ui.layer_id() && in_list(w.rect) && !w.sense.senses_drag())?;
        drawn
            .get_layer(from.layer_id)
            .filter(|w| {
                w.enabled
                    && w.sense.is_focusable()
                    && w.rect.is_positive()
                    && in_list(w.rect)
                    && w.rect.center().y < from.rect.center().y - 1.0
            })
            .max_by(|a, b| a.rect.center().y.total_cmp(&b.rect.center().y))
            .map(|w| w.id)
    });
    if let Some(above) = above
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp))
    {
        ui.memory_mut(|m| {
            m.request_focus(above);
            m.move_focus(egui::FocusDirection::None);
        });
        ui.ctx().request_repaint();
    }
}

impl Launcher {
    /// "More settings" was chosen: the fold opens or closes, and the choice is saved for the next
    /// start. Only this saves it; a link or a search result unfolds for its visit alone.
    fn toggle_more_settings(&mut self, commands: &mut Vec<Command>) {
        self.settings_view.toggle_rail();
        self.settings.settings_more_open = self.settings_view.rail_more;
        commands.push(Command::SaveSettings);
    }

    /// Escape or B dismisses one layer at a time: the menu of who the settings are for, an inline
    /// confirmation, a preset's comparison, the search field, its results, "Customized only", then on a narrow window a section's page for the
    /// list. True when the page stays.
    pub(super) fn escape_search(&mut self) -> bool {
        // A row's "…" menu, whose button takes the focus back.
        if let Some(menu) = self.settings_view.row_menu.take()
            && matches!(
                self.screen,
                Screen::Profiles | Screen::Shortcuts | Screen::StreamHotkeys | Screen::Controllers
            )
        {
            self.settings_view.row_menu_left = Some(menu);
            return true;
        }
        if !matches!(
            self.screen,
            Screen::Settings
                | Screen::HostSettings(_)
                | Screen::AppSettings(_)
                | Screen::ProfileSettings(_)
        ) {
            return false;
        }
        let view = &mut self.settings_view;
        if std::mem::take(&mut view.scope_open) {
            view.scope_refocus = true;
            return true;
        }
        if std::mem::take(&mut view.confirm_reset) {
            view.focus_reset = true;
            return true;
        }
        if view.presets.cancel() {
            return true;
        }
        if view.search_focused {
            // The rows take the focus the field gives up, so the D-pad carries on from there.
            (view.search_focused, view.focus_rows) = (false, true);
            view.to_top = true;
            return true;
        }
        if view.searching() {
            view.query.clear();
            view.focus_rows = true;
            view.to_top = true;
            return true;
        }
        if view.customized_only {
            view.set_customized_only(false);
            view.focus_rows = true;
            return true;
        }
        if self.return_to_quick_settings() {
            return true;
        }
        let view = &mut self.settings_view;
        // A section that a game's page linked to leads back to that page.
        if view.page_linked {
            // Closed on the way out, so the main settings open on their list again.
            (view.page_linked, view.page_open) = (false, false);
            return false;
        }
        if view.stacked && view.page_open {
            self.leave_section();
            return true;
        }
        false
    }

    fn return_to_quick_settings(&mut self) -> bool {
        if self.screen == Screen::Settings
            && let Some(row) = self.settings_view.return_quick_row.take()
        {
            self.settings_view.open(QUICK_SETTINGS);
            self.restore_key = Some(row.to_owned());
            return true;
        }
        false
    }

    pub(super) fn settings_page(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        commands: &mut Vec<Command>,
    ) {
        self.enter_scope(view);
        let layered = self.screen != Screen::Settings;
        // A profile editor has its own search. Back steps through Profiles and then restores
        // the search and focus in the main settings, even if a different setting was edited.
        if let Screen::ProfileSettings(id) = self.screen {
            if self.settings_view.profile_editor.is_none()
                && self.settings_return.screen == Screen::Profiles
            {
                self.settings_view.profile_editor = Some((
                    id,
                    std::mem::take(&mut self.settings_view.query),
                    self.settings_view.customized_only,
                ));
            }
        } else {
            self.settings_view.profile_editor = None;
        }
        // Debug only on request, while one of its settings is changed (here or in the layer being
        // edited), while it is open (a link led there) or while the rows come from every section.
        let debug = self.settings_view.section == en("Debug")
            || self.settings_view.listing()
            || debug_listed(
                &self.settings,
                if layered {
                    Some(&self.edit_overrides)
                } else {
                    self.active_profile().map(|profile| &profile.settings)
                },
            );
        let sections: Vec<&'static str> = SETTINGS_SECTIONS
            .into_iter()
            .filter(|s| {
                !(layered && (*s == "App" || *s == QUICK_SETTINGS)) && (debug || *s != en("Debug"))
            })
            .filter(|s| *s != "AI assistant" || !(layered || self.tv || self.ios))
            .filter(|s| !(self.tv && tv::hides_section(self.apple_tv, s)))
            .collect();
        // The main settings keep their own section: a PC's, game's or profile's settings, which share
        // the view and open on Video, would otherwise leave it there with the list unfolded.
        if layered {
            self.settings_view.from_layered = true;
        } else if std::mem::take(&mut self.settings_view.from_layered) {
            self.settings_view.section = self.settings_view.main_section;
        } else if self.focus_screen
            && self.restore_key.is_none()
            && !self.settings_view.focus_rows
            && self.settings_view.section == self.settings_view.main_section
            && self
                .settings_view
                .last_main_frame
                .is_some_and(|last| last + 1 < ui.ctx().cumulative_frame_nr())
        {
            // A fresh tab visit starts at the defaults. Explicit links and Back keep their destination.
            self.settings_view.open(QUICK_SETTINGS);
            self.settings_view.page_open = false;
        }
        if !sections.contains(&self.settings_view.section) {
            // A page opened anew starts on its first section: Quick settings on the main settings, the
            // few choices most people need, and Video on a PC's, game's or profile's.
            self.settings_view.section = sections[0];
        }
        if !layered {
            self.settings_view.main_section = self.settings_view.section;
            self.settings_view.last_main_frame = Some(ui.ctx().cumulative_frame_nr());
        }
        // A page opened anew starts without the last visit's search; the section stays.
        if self.focus_screen && self.restore_key.is_none() {
            let view = &mut self.settings_view;
            view.query.clear();
            view.set_customized_only(false);
            view.open_previews.clear();
            view.scope_open = false;
            // A PC's, game's or profile's settings start on the list where there is one, unless a game's
            // page linked to the section.
            view.page_linked &= view.focus_rows;
            view.page_open &= !(layered && view.stacked) || view.page_linked;
            (view.confirm_reset, view.to_top) = (false, true);
            view.hdr_probed = false;
        }
        // Not under a dialog, which keeps the focus as long as it is open.
        if std::mem::take(&mut self.settings_view.focus_reset) {
            ui.memory_mut(|m| m.request_focus(widgets::reset_id(self.screen)));
        }
        if matches!(self.dialog, Dialog::None)
            && ui.input(|i| i.modifiers.command && i.key_pressed(Key::F))
        {
            // The field is on the list.
            self.settings_view.page_open &= !self.settings_view.stacked;
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        // A changed search, typed or set, shows its results from the top, heading and all.
        if self.settings_view.query != self.settings_view.shown_query {
            self.settings_view
                .shown_query
                .clone_from(&self.settings_view.query);
            self.settings_view.to_top = true;
        }
        let to_top = if std::mem::take(&mut self.settings_view.to_top) {
            ToTop::Now
        } else {
            self.chrome_to_top()
        };
        let open = if self.settings_view.stacked && !self.settings_view.page_open {
            "list"
        } else {
            self.settings_view.section
        };
        self.page_scrolled = page_scroll(ui, ("settings", open), to_top, |ui| {
            self.settings_body(ui, view, &sections, layered, commands)
        });
        self.save_changed_profile(ui, commands);
        let frame = ui.ctx().cumulative_frame_nr();
        self.settings_view.presets.leave_before(frame);
    }

    /// What scrolls on a settings page. The side list stays in its place below the chrome while the
    /// rows go by, for as long as the window has the room for all of it. On an open iPhone Duo and an Apple
    /// TV it always stays and scrolls by itself (`own_scroll`): each half of a Duo follows the finger on it,
    /// and the remote finds the open section where it was left.
    fn settings_body(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sections: &[&'static str],
        layered: bool,
        commands: &mut Vec<Command>,
    ) {
        let screen = self.screen;
        // A page of one section, in place of the list, leads back to it instead.
        let page_of = self.settings_view.stacked && self.settings_view.page_open;
        let page_start = ui.available_rect_before_wrap().top();
        if !page_of || self.settings_view.listing() {
            self.header(ui, view, commands);
        }
        let fold = safe_area::duo_column_gap(ui.ctx(), ui.ctx().content_rect());
        let up = ui.input(|i| i.modifiers.is_none() && i.key_pressed(Key::ArrowUp));
        let up_from = ui.memory(|m| m.focused()).filter(|_| up);
        // An Apple TV lists the sections down the side, as its own Settings does.
        let wide =
            cfg!(target_os = "tvos") || ui.available_width() >= SIDE_LIST_FROM || fold.is_some();
        if self.settings_view.stacked == wide {
            self.settings_view.stacked = !wide;
            ui.ctx().request_repaint();
        }
        // A window made narrow keeps the page it shows.
        self.settings_view.page_open |= wide;
        // The Controller section's first row stands under a tall card: with the focus there the page would
        // open scrolled, its way back out of sight. The focus waits at the top instead.
        let land = layered
            && self.focus_screen
            && self.restore_key.is_none()
            && self.settings_view.page_open
            && self.settings_view.section == en("Controller");
        if land {
            (self.focus_screen, self.settings_view.focus_rows) = (false, false);
        }
        let page = ui.available_rect_before_wrap();
        // The list's right edge and the rows' left one: there, the two sides of the fold.
        let (list_right, rows_left) = fold.map_or(
            (
                page.left() + SIDE_LIST_W,
                page.left() + SIDE_LIST_W + SIDE_LIST_GAP,
            ),
            |fold| (fold.min, fold.max),
        );
        let mut entries: Vec<(&'static str, Id)> = Vec::new();
        let mut side_bottom = page.top();
        let mut profiles = false;
        // On a narrow window the list and the rows of a search or "Customized only" stand alone.
        let mut rows_shown = true;
        let rows_rect = if wide {
            let height_id = Id::unique("settings-side-height");
            let height = ui.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(0.0);
            let view_top = ui.clip_rect().top() + frame::page_top(ui.ctx());
            let fits = height <= ui.clip_rect().bottom() - view_top;
            let top = if fits {
                page.top().max(view_top)
            } else {
                page.top()
            };
            let list = Rect::from_min_max(
                Pos2::new(page.left(), top),
                Pos2::new(list_right, page.bottom()),
            );
            let own_scroll = fold.is_some() || self.apple_tv;
            let mut add = |side: &mut Ui| {
                self.settings_search(side);
                self.customized_switch(side);
                side.add_space(crate::theme::plugin_metrics::gap(space::S));
                self.section_list(side, sections, layered, ListPlace::Side, commands)
            };
            if own_scroll {
                // It goes with the page's own name above it. Without one nothing moves it, not even the
                // page pulled down past its top.
                let named = page.top() > page_start + 0.5;
                let top = if named {
                    page.top().max(view_top)
                } else {
                    view_top
                };
                let list = list.with_min_y(top);
                (entries, profiles) = narrow::own_scroll(ui, screen, list, add);
            } else {
                let mut side = ui.new_child(
                    UiBuilder::new()
                        .id_salt("settings-sections")
                        .max_rect(list)
                        .layout(Layout::top_down(Align::Min)),
                );
                (entries, profiles) = add(&mut side);
                let drawn = side.min_rect().height();
                ui.data_mut(|d| d.insert_temp(height_id, drawn));
                side_bottom = page.top() + drawn;
            }
            // A row wider than this parts a name from its control.
            let right = if cfg!(target_os = "tvos") {
                page.right()
            } else {
                page.right()
                    .min(rows_left + design_tokens::LAYOUT_SETTINGS_MAX_WIDTH)
            };
            Rect::from_min_max(
                Pos2::new(rows_left, page.top()),
                Pos2::new(right, page.bottom()),
            )
        } else {
            if self.settings_view.page_open && !self.settings_view.listing() {
                self.section_way_back(ui, view, layered, commands);
            } else {
                (entries, profiles) = self.section_page(ui, view, sections, layered, commands);
                rows_shown = self.settings_view.listing();
            }
            let rest = ui.available_rect_before_wrap();
            Rect::from_min_max(rest.min, page.max)
        };
        if self.screen != screen {
            // The menu of who the settings are for led to Profiles, which takes the focus.
            return;
        }
        if profiles {
            self.focused_key = Some("profiles-link".into());
            commands.push(Command::SaveSettings);
            self.open(Screen::Profiles);
            return;
        }
        if !rows_shown {
            self.settings_view.drawn.clear();
            self.settings_view.actions.clear();
            // The page just chosen comes next frame; its rows take the focus then.
            if !self.settings_view.page_open
                && std::mem::take(&mut self.settings_view.focus_rows)
                && let Some(&(_, entry)) = entries
                    .iter()
                    .find(|&&(name, _)| name == self.settings_view.section)
            {
                ui.memory_mut(|m| m.request_focus(entry));
            }
            return;
        }
        let mut column = ui.new_child(
            UiBuilder::new()
                .id_salt("settings-rows")
                .max_rect(rows_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        let keys = !matches!(self.input_source, crate::input_source::InputSource::None);
        let profile_result = !layered && self.profiles_match_search();
        let mut manage = self.section_title(&mut column, view, profile_result, commands);
        if self.screen != screen {
            // The menu of who the settings are for led to Profiles.
            return;
        }
        if layered {
            self.layer_header(&mut column);
        } else if !self.settings_view.listing()
            // The cards say it themselves, unless a rule decides, which only the notice's page changes.
            && (!preset_section(self.settings_view.section) || self.profile_decided())
        {
            manage |= self.active_profile_notice(&mut column);
        }
        if manage {
            self.focused_key = Some("profiles-notice".into());
            commands.push(Command::SaveSettings);
            self.open(Screen::Profiles);
            return;
        }
        // The player's profiles and Android's Presets, under the section's title and above the rows they
        // change; a PC's, game's or profile's settings, a search and "Customized only" have none.
        if !layered && !self.settings_view.listing() && preset_section(self.settings_view.section) {
            let brief = self.settings_view.section == QUICK_SETTINGS;
            if self.presets_row(&mut column, brief, commands) {
                commands.push(Command::SaveSettings);
                self.open(Screen::Profiles);
                return;
            }
            // A card of its own: the rows' group would otherwise join it.
            column.add_space(crate::theme::plugin_metrics::gap(space::L));
        }
        let before = (layered && keys).then(|| self.edit_overrides.keys().count());
        self.settings_rows(&mut column, view, commands, profile_result);
        // The first override adds Clear all above the rows and the row's scope can wrap.
        // Follow the same control once the new layout has placed it, even if its id didn't change.
        if let Some(id) = self.settings_view.reveal_after_edit.take()
            && keys
            && ui.memory(|m| m.has_focus(id))
            && let Some(control) = ui.ctx().read_response(id)
            && control.layer_id == ui.layer_id()
        {
            self.reveal(&control);
        }
        if before.is_some_and(|count| count != self.edit_overrides.keys().count()) {
            self.settings_view.reveal_after_edit = ui.memory(|m| m.focused());
            ui.ctx().request_repaint();
        }
        // Neither child moved the page along: the rows and the list are what it holds.
        let bottom = column.min_rect().bottom().max(side_bottom);
        ui.advance_cursor_after_rect(Rect::from_min_max(
            page.min,
            Pos2::new(page.right(), bottom),
        ));
        if self.screen == screen {
            if std::mem::take(&mut self.settings_view.focus_rows)
                && let Some(&(_, entry)) = entries
                    .iter()
                    .find(|&&(name, _)| name == self.settings_view.section)
            {
                ui.memory_mut(|m| m.request_focus(entry));
            }
            if land {
                let entry = entries.iter().find(|&&(name, _)| name == en("Controller"));
                let at = entry.map_or(Id::unique("back"), |&(_, entry)| entry);
                ui.memory_mut(|m| m.request_focus(at));
            }
            self.keep_to_values(ui);
            if wide {
                self.left_to_sections(ui, rows_rect, &entries);
                if self.apple_tv {
                    end_of_column(ui, rows_rect);
                    up_the_list(ui, rows_rect);
                }
                self.right_to_rows(ui, &entries);
            }
            if fold.is_some() {
                up_the_rows(ui, rows_rect, up_from);
            }
        }
    }

    /// Right from an entry in the section list goes to the open section's first row, as Left from
    /// the rows comes back to its entry: the rows are what the list opens, and the nearest control
    /// to the right of an entry low in the list is some row's halfway down (Streaming's opacity).
    fn right_to_rows(&mut self, ui: &Ui, entries: &[(&'static str, Id)]) {
        if egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let Some(id) = ui.memory(|m| m.focused()) else {
            return;
        };
        if !entries.iter().any(|&(_, entry)| entry == id) {
            return;
        }
        if ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight))
        {
            // egui's own move is cancelled; the first row takes focus next frame.
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.settings_view.focus_rows = true;
            ui.ctx().request_repaint();
        }
    }

    /// Up and Down from a row's value go to the next row's value, not to the Reset or Keep beside it, which
    /// can stand right under a wider value. From one of those they stay with them. egui moves the focus at
    /// the end of the frame, so its move is corrected on the next one.
    fn keep_to_values(&mut self, ui: &Ui) {
        let view = &mut self.settings_view;
        let from = view.vertical_from.take();
        let Some(id) = ui.memory(|m| m.focused()) else {
            return;
        };
        if egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let beside = view.actions.iter().find(|(action, _)| *action == id);
        if let (Some(from), Some(&(_, value))) = (from, beside)
            && from != value
            // Of buttons side by side the value is all of them, which takes no focus: it would be gone.
            && ui
                .ctx()
                .read_response(value)
                .is_some_and(|r| r.sense.is_focusable())
        {
            ui.memory_mut(|m| m.request_focus(value));
            ui.ctx().request_repaint();
            return;
        }
        let vertical = ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: Key::ArrowDown | Key::ArrowUp, pressed: true, modifiers, .. } if !modifiers.any())
            })
        });
        if vertical && beside.is_none() {
            view.vertical_from = Some(id);
            ui.ctx().request_repaint();
        }
    }

    /// Left from a control in the rows goes to the open section's entry in the list, never to whatever egui's nearest-widget search finds above, such as
    /// the header, another chip or another row's Reset. egui moves the focus at the end of the
    /// frame, so a move to anything outside the row it left is corrected on the next one: a
    /// control with another left of it in its row (its Reset) still goes there, and a slider or a
    /// number field keeps the key for itself.
    fn left_to_sections(&mut self, ui: &Ui, rows: Rect, entries: &[(&'static str, Id)]) {
        if egui::Popup::is_any_open(ui.ctx()) {
            self.settings_view.left_from = None;
            return;
        }
        let focused = ui.memory(|m| m.focused());
        let rect = |id: Id| ui.ctx().read_response(id).map(|r| r.rect);
        // `rows` ends one window below the page's top and scrolls away with it; the rows go on below.
        let in_rows = |id: Id| {
            rect(id).is_some_and(|r| {
                rows.x_range().contains(r.center().x) && r.center().y >= rows.top()
            })
        };
        if let Some((from, from_rect)) = self.settings_view.left_from.take() {
            let open = entries
                .iter()
                .find(|&&(name, _)| name == self.settings_view.section);
            // In the same row: beside the control focus left, not above or below it.
            let same_row = |id: Id| {
                in_rows(id)
                    && rect(id).is_some_and(|r| {
                        r.top() < from_rect.bottom() && from_rect.top() < r.bottom()
                    })
            };
            let strayed = focused.is_some_and(|id| {
                (id == from || !same_row(id)) && open.is_none_or(|&(_, entry)| entry != id)
            });
            if let (true, Some(&(_, entry))) = (strayed, open) {
                ui.memory_mut(|m| m.request_focus(entry));
                ui.ctx().request_repaint();
            }
        }
        // Only track unconsumed Left keys: sliders and text fields consume Left for themselves.
        let left = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::ArrowLeft, pressed: true, modifiers, .. } if !modifiers.any())));
        if let Some(from) = focused.filter(|&id| left && in_rows(id)) {
            // On an Apple TV the focus goes there at once: its ring would show for a frame on the section
            // that happens to stand on the row's line.
            if self.apple_tv
                && first_of_row(ui, from, rows)
                && let Some(&(_, entry)) = entries
                    .iter()
                    .find(|&&(name, _)| name == self.settings_view.section)
            {
                ui.memory_mut(|m| {
                    m.request_focus(entry);
                    m.move_focus(egui::FocusDirection::None);
                });
                ui.ctx().request_repaint();
                return;
            }
            self.settings_view.left_from = rect(from).map(|r| (from, r));
            // The frame that corrects the move, even when nothing else asks for one.
            ui.ctx().request_repaint();
        }
    }

    /// While a profile is in use, the page says so: its values show at the settings it changes
    /// (`profile_values`). True when Manage profiles was chosen.
    fn active_profile_notice(&mut self, ui: &mut Ui) -> bool {
        let Some(name) = self.active_profile().map(|p| p.name.clone()) else {
            return false;
        };
        let words = trf(
            "Streams on this network use the profile {}. Its values show at the settings it changes.",
            &[&name],
        );
        let manage = notice(ui, &words, en("Manage profiles"));
        self.focus_item(&manage, "profiles-notice", false);
        manage.clicked()
    }

    /// The open section's name with the control that says who the settings are for, or what a search
    /// found. True when the search's link to Profiles was chosen.
    fn section_title(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        profile_result: bool,
        commands: &mut Vec<Command>,
    ) -> bool {
        if !self.settings_view.searching() {
            let words = if self.settings_view.customized_only {
                tr("Customized settings")
            } else {
                tr(self.settings_view.section)
            };
            // The stacked global list already has the picker beside Settings.
            // A Duo section puts Back in the rail, so it still needs its own picker.
            let global_list = self.screen == Screen::Settings && self.settings_view.listing();
            if self.settings_view.stacked && (global_list || safe_area::duo(ui.ctx()).is_none()) {
                heading(ui, words, ui.available_width());
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            } else {
                self.page_head(ui, view, words, commands);
            }
            return false;
        }
        let query = self.settings_view.query.trim().to_owned();
        heading(
            ui,
            &trf("Results for “{}”", &[&query]),
            ui.available_width().min(SETTINGS_W),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        let total: usize = self.settings_view.found.iter().sum();
        let mut manage = false;
        ui.horizontal_wrapped(|ui| {
            if (total > 0 || profile_result) && quiet_button(ui, "Clear search").clicked() {
                self.settings_view.query.clear();
                self.settings_view.to_top = true;
                ui.memory_mut(|m| m.request_focus(search_id()));
            }
            if profile_result {
                let link = quiet_button(ui, "Manage profiles");
                if std::mem::take(&mut self.settings_view.focus_rows) {
                    link.request_focus();
                }
                self.focus_item(&link, "profiles-notice", false);
                manage = link.clicked();
            }
        });
        manage
    }

    /// A title with the control that says who the settings are for at its end, or under it where both
    /// have no room beside each other.
    fn page_head(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        words: &str,
        commands: &mut Vec<Command>,
    ) {
        let width = ui.available_width().min(SETTINGS_W);
        let title_w = title_line(ui, words, f32::MAX).size().x;
        let room = width - title_w - crate::theme::plugin_metrics::gap(space::L);
        if room >= 160.0 {
            ui.allocate_ui_with_layout(
                vec2(width, CONTROL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(vec2(width, CONTROL_HEIGHT));
                    heading(ui, words, title_w + 1.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.scope_control(ui, view, room.min(360.0), commands);
                    });
                },
            );
        } else {
            heading(ui, words, width);
            self.scope_control(ui, view, width, commands);
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    }

    /// The open section's rows, or every row the search finds or "Customized only" lists.
    fn settings_rows(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        commands: &mut Vec<Command>,
        profile_result: bool,
    ) {
        let display = self.display;
        let (screen_keyboard, wayland) = (self.screen_keyboard, self.wayland);
        let taps_kept = self.taps_kept;
        let layered = self.screen != Screen::Settings;
        let (searching, listing) = (self.settings_view.searching(), self.settings_view.listing());
        let open = self.settings_view.section;
        let mut links: Vec<(&str, Response)> = Vec::new();
        let layers = self.edit_layers();
        let mut profile = self.profile_values();
        let mut shown = profile.as_ref().map(ProfileValues::shown);
        let inherited = &self.inherited_settings;
        // Variable refresh rate needs tearing on Windows and VRR capability on Linux: where the
        // display can't, VRR is not active and its row is not offered.
        let vrr_capable = self.vrr_capable();
        let overrides = &mut self.edit_overrides;
        let own = match self.screen {
            Screen::HostSettings(_) => en("For this PC"),
            Screen::ProfileSettings(_) => en("In this profile"),
            _ => en("Custom for this game"),
        };
        let style = crate::glyphs::Style::of(view.pads);
        // Coming back from a sub-page, the link that opened it takes focus instead.
        let focus_first = self.focus_screen && self.restore_key.is_none();
        if focus_first {
            self.focus_screen = false;
        }
        let focus_first = focus_first || self.settings_view.focus_rows;
        let mut rows = Rows {
            layer: layered.then_some((inherited, overrides)),
            screen: self.screen,
            layer_id: Id::unique((
                "settings-layer",
                self.screen,
                self.editing_app.as_ref().map(|app| app.id),
            )),
            display_modes: true,
            profile: profile.as_mut(),
            sources: &self.inherited_from,
            commands_offered: self.client_commands
                && !self.tv
                && !self.ios
                && !matches!(self.screen, Screen::ProfileSettings(_)),
            own,
            query: Query::new(&self.settings_view.query),
            pass: 0,
            hits: Vec::new(),
            at: 0,
            also: None,
            open,
            section: "",
            group: "",
            heading: None,
            only: &[],
            part: None,
            line: None,
            above: None,
            actions: Vec::new(),
            found: [0; SECTION_COUNT],
            shown: true,
            more: self.settings_view.more,
            mains: 0,
            folded: 0,
            fold: None,
            fold_at: None,
            toggled: None,
            focus_first,
            reset_drawn: Vec::new(),
            defaults: default_settings(self.tv && !self.apple_tv),
            display,
            style,
            drawn: Vec::new(),
            action: None,
            note: None,
            room: 0.0,
            idle: None,
            held: false,
            defer_reset: false,
            reset_clicked: false,
            under: None,
            of_profile: false,
            custom_reset: None,
            preview: None,
            preview_override: None,
            preview_matched: false,
            open_previews: &mut self.settings_view.open_previews,
            customized: (self.settings_view.customized_only)
                .then_some(&mut self.settings_view.customized_kept),
            tv: self.tv,
            apple_tv: self.apple_tv,
            ios: self.ios,
            touch_screen: self.touch_screen,
        };
        let screen = self.screen;
        // Bitrate on mobile data is the profiles' cap, for every stream: on the main settings, once
        // this device was on mobile data or a cap is set (Android's mobileBitrateShown).
        let mut mobile_limit = self.profiles.mobile_limit_kbps;
        let mobile_shown = !layered
            && (self.network.kind(&self.profiles.home_wifi) == crate::network_types::Kind::Mobile
                || mobile_limit > 0);
        // Jumbo video packets are shown only where a saved PC offers more than stock packets.
        let jumbo_offered = !layered
            && view.hosts.list.iter().any(|h| {
                h.info
                    .as_ref()
                    .is_some_and(|i| i.capabilities.max_video_packet() > 0)
            });
        // Sound quality (>48 kHz) is offered only when the relevant PC supports wire v2 (1152 B,
        // Traverse IPv6 safe) and advertises a rate above 48 kHz in serverinfo.
        let host_offers_hires = |h: &Host| {
            h.info.as_ref().is_some_and(|i| {
                i.capabilities.audio_hires_pcm_version()
                    >= i32::from(rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION)
                    && i.capabilities.audio_hires_max_rate() > 48_000
            })
        };
        let hires_offered = match screen {
            Screen::HostSettings(id) | Screen::AppSettings(id) => view
                .hosts
                .list
                .iter()
                .find(|h| h.id == id)
                .is_some_and(host_offers_hires),
            _ => view.hosts.list.iter().any(host_offers_hires),
        };
        // The tests a PC's own page runs on that PC and the main settings on a paired one.
        let connection_pcs = test_pcs(screen, view.hosts, |_| true);
        let pace_pcs = test_pcs(screen, view.hosts, |h| {
            h.info.as_ref().is_some_and(|i| i.pyrowave_burst_probe) || h.record.pace.is_some()
        });
        let open_game = self.open_game.as_ref().map(|g| g.title.clone());
        let (custom_size_on, custom_fps_on) = (&mut self.custom_size, &mut self.custom_fps);
        let confirm_reset = &mut self.settings_view.confirm_reset;
        let test_pc = &mut self.settings_view.test_pc;
        let requested = |provider: &str| {
            self.settings_view
                .query
                .split_whitespace()
                .any(|w| w.eq_ignore_ascii_case(provider))
        };
        let show_steamgriddb = self.picture_waits.is_some() || requested("SteamGridDB");
        let show_igdb = requested("IGDB");
        let game_info_keys = &mut self.game_info_keys;
        let ui_zoom = self.settings.ui_zoom;
        let s = if layered {
            &mut self.edit_settings
        } else {
            shown.as_mut().unwrap_or(&mut self.settings)
        };
        let (
            before_window_mode,
            before_windowed_launcher,
            before_wake_relay,
            before_internet_play,
            before_mcp_enabled,
            before_sharp_color,
        ) = (
            s.window_mode,
            s.windowed_launcher,
            s.wake_relay,
            s.internet_play,
            s.mcp_allow_requests,
            sharp_color(s),
        );
        let before_digest = (!self.settings_dirty).then(|| s.digest());
        let mut reset_all = false;
        let mut instead = None;
        let reset_stream;
        // A page the rows open: Controller buttons (with the test on or off), Help, About, the
        // latency benchmark.
        let (mut open_controllers, mut open_help) = (None, false);
        let mut restart = false;
        let mut open_page: Option<Screen> = None;
        let mut jump_section = None;
        let open_hdr_cal;
        let open_color_lut;
        let section_toast;
        {
            // The GPU decoder's probe runs in the background, on the renderer's adapter and the HDR
            // plane format, and only when it matters: PyroWave is selected or the codec menu is
            // open. PyroWave is not offered while it fails, and the reason is shown with the
            // decoder setting in Debug.
            let probe_device = self.gpu_device.unwrap_or(0);
            let (gpu_mode, ten_bit, auto_renderer) = (
                s.pyrowave_decoder == crate::config::PyroWaveDecoder::Gpu,
                s.hdr,
                s.renderer == crate::config::Renderer::Auto,
            );
            // A TV without PyroWave has no decoder to ask (its PyroWave streams as Automatic).
            let gpu_decoder_error = if s.codec.is_pyrowave() && tv::pyrowave_offered(self.tv) {
                run_gpu_probe(ui, probe_device, gpu_mode, ten_bit, auto_renderer)
            } else {
                None
            };

            let mut ctx = SectionsCtx {
                display,
                screen_keyboard,
                taps_kept,
                wayland,
                layered,
                ui_zoom,
                layers: &layers,
                open,
                vrr_capable,
                mobile_shown,
                jumbo_offered,
                hires_offered,
                mobile_limit,
                connection_pcs: &connection_pcs,
                pace_pcs: &pace_pcs,
                open_game: &open_game,
                custom_size_on,
                custom_fps_on,
                confirm_reset,
                test_pc,
                game_info_keys,
                show_steamgriddb,
                show_igdb,
                links: &mut links,
                reset_all,
                reset_stream: false,
                controller_test: &mut self.controller_test,
                studio: &mut self.settings_view.studio,
                saved_shortcuts: &self.shortcuts.data,
                open_controllers,
                open_help,
                restart,
                open_page,
                jump_section,
                open_hdr_calibration: false,
                hdr_calibration_summary: hdr_calibration::summary_for_display(
                    &self.hdr_calibration_store,
                    &self.current_display_id,
                ),
                open_color_lut: false,
                color_lut_summary: color_lut::summary_for_display(
                    &self.color_lut_store,
                    &self.current_display_id,
                ),
                probe_device,
                gpu_mode,
                ten_bit,
                auto_renderer,
                gpu_decoder_error,
                fullscreen_modes: &self.fullscreen_modes,
                hdr_display: self.hdr_display,
                hdr_switchable: self.hdr_switchable,
                hdr_display_probe: self.hdr_display_probe,
                toast: None,
                hdr_probed: self.settings_view.hdr_probed,
                pin: &mut self.pin,
                sign_in: self.sign_in,
                wake_relay: &self.wake_relay,
                mcp_bridge_status: &self.mcp_bridge_status,
                assist: &self.assist,
                pad_rumble_support: &self.pad_rumble_support,
                update_status: &self.update_status,
                screen,
                style,
            };
            // Browsing draws the rows once, the essential settings once for each of their passes, a
            // search once for each rank it found, best first.
            const ALL: &[&str] = &[];
            let passes: Vec<(u8, &'static [&'static str])> = if searching {
                (0..settings_search::RANKS)
                    .map(|rank| (rank, ALL))
                    .collect()
            } else if rows.essentials() {
                essentials::PASSES
                    .iter()
                    .map(|(_, only)| (0, *only))
                    .collect()
            } else {
                vec![(0, ALL)]
            };
            for (rank, only) in passes {
                if !rows.start_pass(rank) {
                    continue;
                }
                rows.only = only;
                video_sections::draw_video_sections(ui, view, s, &mut rows, &mut ctx);
                controls_sections::draw_controls_sections(
                    ui, view, commands, s, &mut rows, &mut ctx,
                );
                assist_card::section(ui, commands, s, &mut rows, &mut ctx);
                advanced_sections::draw_advanced_sections(ui, commands, s, &mut rows, &mut ctx);
                rows.finish(ui);
            }
            rows.settle(s);
            mobile_limit = ctx.mobile_limit;
            reset_all = ctx.reset_all;
            reset_stream = ctx.reset_stream;
            open_controllers = ctx.open_controllers;
            open_help = ctx.open_help;
            restart = ctx.restart;
            open_page = ctx.open_page;
            jump_section = ctx.jump_section;
            open_hdr_cal = ctx.open_hdr_calibration;
            open_color_lut = ctx.open_color_lut;
            section_toast = ctx.toast.take();
            self.hdr_display = ctx.hdr_display;
            self.settings_view.hdr_probed = ctx.hdr_probed;

            // Nothing lends a USB device from here: said to whoever looks for it.
            let looks_for_usb = searching
                && (self.tv || !crate::device::HAS_USB_DEVICES)
                && choices::looks_for_usb_devices(&rows.query);
            if looks_for_usb {
                choices::usb_devices_elsewhere(ui);
            } else if searching && !profile_result && rows.found.iter().sum::<usize>() == 0 {
                instead = no_results(ui, self.settings_view.query.trim());
            } else if listing && !searching && rows.drawn.is_empty() {
                nothing_customized(ui, layered);
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
        }
        match instead {
            Some(NoResults::Clear) => {
                self.settings_view.query.clear();
                self.settings_view.to_top = true;
                ui.memory_mut(|m| m.request_focus(search_id()));
            }
            Some(NoResults::ConnectionTest) => jump_section = Some((en("Streaming"), None)),
            Some(NoResults::ControllerButtons) => open_controllers = Some(false),
            Some(NoResults::Help) => open_help = true,
            None => {}
        }
        if reset_all {
            // The profiles are kept: the main settings alone go back, under the one in use.
            if let Some(profile) = &mut rows.profile {
                profile.main = reset_to_defaults(&profile.main, self.tv && !self.apple_tv);
                *s = profile.shown();
            } else {
                *s = reset_to_defaults(s, self.tv && !self.apple_tv);
            }
            (*custom_size_on, *custom_fps_on) = (None, None);
            // The cap for mobile data is a row of the page too, though the profiles keep it.
            if mobile_shown && !self.ios {
                mobile_limit = 0;
            }
            if self.sign_in == Some(true) {
                commands.push(Command::SetSignIn(false));
            }
        }
        if before_digest.is_some_and(|before| s.digest() != before) {
            self.settings_dirty = true;
        }
        // Apply device-wide changes while the page is open. Private networks
        // must see the Internet Play switch before the user chooses Add.
        if !layered
            && (s.window_mode != before_window_mode
                || s.windowed_launcher != before_windowed_launcher
                || s.wake_relay != before_wake_relay
                || s.internet_play != before_internet_play
                || s.mcp_allow_requests != before_mcp_enabled)
        {
            commands.push(Command::SaveSettings);
        }
        // Switching it is how to ask a PC again that refused it before.
        if sharp_color(s) != before_sharp_color {
            commands.push(Command::AskFullChromaAgain);
        }
        if mobile_limit != self.profiles.mobile_limit_kbps {
            self.profiles.mobile_limit_kbps = mobile_limit;
            commands.push(Command::SaveProfiles);
        }
        let toggled = rows.toggled;
        let found = rows.found;
        let (drawn, actions) = (rows.drawn, rows.actions);
        let focus_first = rows.focus_first;
        if listing && found != self.settings_view.found {
            ui.ctx().request_repaint();
        }
        if let Some(profile) = profile {
            self.keep_profile_values(profile);
        }
        self.settings_view.found = found;
        self.settings_view.drawn = drawn;
        self.settings_view.actions = actions;
        // Still waiting when no row was drawn to take it.
        self.settings_view.focus_rows &= focus_first;
        if let Some(at) = toggled {
            self.settings_view.more[at] = !self.settings_view.more[at];
            self.settings.settings_more_sections = self.settings_view.remembered_sections();
            commands.push(Command::SaveSettings);
        }
        let link = open_controllers.map(|test| match test {
            true => "controller-test-link",
            false => "controllers-link",
        });
        let link = link.filter(|link| links.iter().any(|(key, _)| key == link));
        for (key, response) in links {
            self.focus_item(&response, key, false);
        }
        if let Some(test) = open_controllers {
            if test {
                self.controller_test.start();
            } else {
                self.controller_test.finish();
            }
            // Back returns to the row, also when a pointer opened it and the focus was elsewhere.
            if let Some(link) = link {
                self.focused_key = Some(link.to_owned());
            }
            let scope = match self.screen {
                Screen::HostSettings(id) => ControllerScope::Pc(id),
                Screen::AppSettings(id) => ControllerScope::Game(id),
                _ => ControllerScope::Main,
            };
            if scope == ControllerScope::Main {
                commands.push(Command::ControllerSettings);
            } else {
                commands.extend(self.screen.save_command());
                self.open_controllers(scope, view.pads);
            }
        }
        if open_help {
            commands.push(Command::SaveSettings);
            self.open(Screen::Help);
        }
        if restart {
            commands.push(Command::RestartNightjar);
        }
        if let Some((section, source)) = jump_section {
            self.settings_view.open(section);
            if open == QUICK_SETTINGS && !listing {
                self.settings_view.return_quick_row = source;
            }
            self.settings_view.focus_rows = true;
            ui.ctx().request_repaint();
        }
        if let Some(page) = open_page {
            commands.push(Command::SaveSettings);
            self.open(page);
        }
        if reset_stream && self.screen == Screen::Settings {
            self.ask(Dialog::ConfirmStreamReset);
        }
        if open_hdr_cal {
            commands.push(Command::SaveSettings);
            self.open_hdr_calibration();
        }
        if open_color_lut {
            commands.push(Command::SaveSettings);
            self.color_lut_error = None;
            self.dialog = Dialog::ColorLut;
            self.focus_dialog = true;
        }
        if let Some(msg) = section_toast {
            self.toast(msg);
        }
    }

    /// Use the current screen's capabilities, as a choice in Quick settings would.
    pub(super) fn reset_stream_settings(
        &mut self,
        ctx: &egui::Context,
        commands: &mut Vec<Command>,
    ) {
        if self.screen != Screen::Settings {
            return;
        }
        let caps = simple_caps(
            &self.display,
            self.hdr_display,
            Self::vrr_offered_for(self.tearing_supported),
        );
        let before_sharp_color = sharp_color(&self.settings);
        let display = self.display;
        self.reset_with_undo(ctx, commands, |s| {
            simple_apply(s, &display, &caps, simple::recommended(&caps));
        });
        if sharp_color(&self.settings) != before_sharp_color {
            commands.push(Command::AskFullChromaAgain);
        }
    }

    /// Settings at one of its sections with the focus on its rows: leaving a stream for the controller editor opens it so.
    pub fn open_settings_section(&mut self, section: &'static str) {
        self.open_settings();
        // The main settings' own section would come back in its place.
        self.settings_view.from_layered = false;
        self.show_settings_section(section);
    }

    /// The settings just opened, the main ones or a PC's or game's, at one of their sections with the focus on its rows.
    pub(super) fn show_settings_section(&mut self, section: &'static str) {
        self.settings_view.open(section);
        self.settings_view.focus_rows = true;
    }
}

#[cfg(test)]
mod tests;
