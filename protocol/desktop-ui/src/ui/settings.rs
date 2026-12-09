//! The settings page: a list of sections on the left (chips on a narrow window), Profiles above
//! them, and the open section's rows on the right. Each section shows its main rows first, as
//! Android's `settings_tiers.xml` lists them, then a counted fold, "More … settings (n)", over the
//! rest in their groups. A row shows its value; its one-line hint shows while the pointer is over
//! it or focus is in it. A row that another setting or this device rules out is not drawn. A search
//! finds rows in every section, folded or not. A PC's, game's or profile's settings show the same
//! rows, each with a box that keeps its value for that layer.

use super::*;
use nightjar_policy::choices::{BackButton, LowerBitrate, Roaming, SystemKeys};
use nightjar_policy::controllers::Controllers;
use nightjar_policy::open_play::StartScreen;
use nightjar_policy::presets::{self, Preset};
use nightjar_policy::simple_profile as simple;
use crate::config::FramePacing;
use nightjar_policy::stream_menu::{Hotkey, NO_TILE};

/// The settings sections in the order Android lists them (App only on the main settings). Recommended is
/// the simple layer (SimpleProfile): three plain choices over the settings the other sections hold.
pub(super) const SETTINGS_SECTIONS: [&str; SECTION_COUNT] = [en("Recommended"), en("Video"), en("Display & image"), en("Controller"), en("Mouse & keyboard"), en("Audio"), en("Streaming"), en("App"), en("Advanced"), en("Debug")];
/// How many sections there are; Controller is the controller editor, every controller setting in one place.
pub(super) const SECTION_COUNT: usize = 10;

/// The sections the list always shows, simple first; "More settings" unfolds Profiles and the
/// other sections under them, as Android's overview does (`StreamSettings.RAIL_FOLDED`). A PC's,
/// game's or profile's settings list every section they have: they are the detail already.
pub(super) const RAIL_MAIN: [&str; 5] = [en("Recommended"), en("Controller"), en("Mouse & keyboard"), en("Audio"), en("App")];

/// Whether this section's entry sits behind "More settings" on the main settings.
pub(super) fn rail_folded(section: &str) -> bool {
    !RAIL_MAIN.contains(&section)
}

/// Shared default [`Settings`] instance so per-frame settings rendering and diff checks never
/// rebuild the 140-field struct.
pub(super) fn default_settings() -> &'static Settings {
    static DEFAULTS: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
    DEFAULTS.get_or_init(Settings::default)
}

/// Whether a Debug setting is not at its default: the section then shows without "Show debug
/// settings", so a changed diagnostic is never out of sight.
pub(super) fn debug_changed(s: &Settings) -> bool {
    let defaults = default_settings();
    SECTION_KEYS[section_index(en("Debug"))].iter().flat_map(|keys| keys.iter()).any(|key| s.field_differs(defaults, key))
}

/// Whether the list of sections shows Debug: asked for with "Show debug settings", a Debug setting
/// is changed, or the layer being edited (a PC's, game's or profile's) sets one.
pub(super) fn debug_listed(s: &Settings, layer: Option<&Overrides>) -> bool {
    s.show_debug_settings || debug_changed(s) || layer.is_some_and(|layer| SECTION_KEYS[section_index(en("Debug"))].iter().any(|keys| layer.has(keys)))
}

/// Every setting row's keys, by section, in the order the page draws them with every fold open;
/// the first key names the row. Rows that show only with another setting (Custom resolution,
/// Bitrate, the controller mouse's options) share their keys or are listed where they show. Action
/// rows (a page, a test) store nothing and are not listed. A test keeps this equal to what the
/// page draws.
pub(super) const SECTION_KEYS: [&[&[&str]]; SECTION_COUNT] = [
    &[&["simple_smoothness"], &["simple_picture"], &["simple_hdr"]],
    &[&["width", "height", "native_scale"], &["fps"], &["bitrate_kbps"], &["hdr"], &["hdr_max_brightness"], &["lower_bitrate"], &["mobile_bitrate_kbps"], &["codec"], &["hdr_format"],
        &["prefer_yuv444"], &["sdr_10bit"], &["frame_warp"], &["adaptive_quality"], &["quality_min_short_edge"], &["quality_min_fps"],
        &["hdr_desktop_brightness"], &["rtx_hdr"], &["rtx_video"]],
    &[&["window_mode"], &["video_scaling"], &["stream_orientation"], &["safe_area_fit"], &["flip_screen"], &["vrr"],
        &["frame_pacing"], &["vsync"], &["fractional_vsync"],
        &["upscaling"], &["upscale_sharpness"], &["align_video_top"], &["full_range"],
        &["host_display", "virtual_display"], &["virtual_display_scale"], &["virtual_display_dpi"]],
    // Controller, the controller editor: its main rows, then Controllers, Stream menu and USB.
    &[&["controllers", "multi_controller"], &["deadzone"], &["trigger_deadzone"], &["disable_rumble", "rumble_feel"],
        &["show_onscreen_controls"], &["osc_auto_hide"], &["osc_only_l3_r3"], &["osc_opacity"], &["osc_scale"], &["osc_stick_mode"], &["osc_haptics"],
        &["device_haptics_fallback"], &["gamepad_motion_fallback"],
        &["emulated_controller"], &["stick_outer_deadzone"], &["controller_motion"], &["swap_face_buttons"], &["gamepad_quit_combo"],
        &["controller_mouse"], &["analog_scrolling"], &["mouse_fixed_step"], &["mouse_emulation_sensitivity"], &["gamepad_touchpad_as_mouse"], &["background_controllers"], &["disable_ui_gamepad"],
        &["gamepad_menu_combo"], &["control_center_scale"], &["guide_hold_ms"], &["back_opens_menu", "back_as_guide"], &["stream_menu_buttons"],
        &["controller_audio"], &["usb_forwarding"]],
    // Mouse & keyboard: pointer, touchpad and keyboard rows.
    &[&["touch_mode"], &["three_finger_tap"], &["four_finger_tap"], &["pinch_to_zoom"],
        &["mouse_mode"], &["pointer_region_lock"],
        &["mouse_speed"], &["mouse_nav_buttons"], &["native_touchpad"],
        &["keyboard_follows_text_fields"], &["clipboard_sync"],
        &["capture_system_keys", "system_keys_fullscreen_only"], &["right_alt_as_meta"], &["swap_macos_modifiers"]],
    &[&["audio"], &["play_audio_on_host"], &["microphone"], &["mic_input_device"], &["mic_allow_bluetooth"], &["mic_echo_cancel"], &["mic_noise_suppression"], &["mic_auto_gain"], &["mic_gain"],
        &["audio_haptics"], &["audio_haptics_scene"], &["audio_haptics_target"], &["audio_haptics_intensity"],
        &["audio_output_device"], &["mute_audio"], &["mute_on_focus_loss"], &["audio_passthrough"]],
    &[&["overlay", "overlay_mode"], &["overlay_position"], &["overlay_opacity"], &["auto_reconnect"],
        &["client_roaming", "roaming_metered"], &["network_grace_ms"], &["jumbo_frames"], &["internet_play"], &["wake_on_lan"], &["hide_connection_warnings"],
        &["compact_overlay_device_info"], &["floating_stream_button"], &["dual_screen"], &["second_screen_width", "second_screen_height"], &["input_only_any_host"], &["wake_relay"]],
    &[&["theme"], &["language"], &["open_on_start", "console_home"], &["quick_resume"], &["ui_sounds"], &["check_updates"], &["windowed_launcher"], &["minimize_to_tray"], &["home_card_size"],
        &["show_debug_settings"], &["ui_zoom"], &["high_contrast"], &["reduce_motion"]],
    &[&["graphics_card"], &["renderer"], &["display_output"], &["steamos_dock_vrr_recovery"]],
    &[&["error_correction"],
        &["pyrowave_decoder"],
        &["decoder"], &["cursor_shapes"]],
];

/// The Resolution menu after Native: Android's 16:9 sizes with common PC and laptop ones, then
/// 16:10, then ultrawide. Custom… takes any other size.
pub(super) const RESOLUTIONS: [(u32, u32); 15] = [
    (640, 360), (854, 480), (1280, 720), (1366, 768), (1600, 900), (1920, 1080), (2560, 1440), (3840, 2160),
    (1280, 800), (1920, 1200), (2560, 1600), (3840, 2400),
    (2560, 1080), (3440, 1440), (5120, 1440),
];

/// The Second screen resolution menu after the screen's own size: Android's
/// `resolution_screen2_values`.
pub(super) const SECOND_SCREEN_RESOLUTIONS: [(u32, u32); 6] =
    [(640, 360), (854, 480), (1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];

/// The Frame rate menu after Display: Android's 30-120 and common monitor rates. Custom… takes
/// any rate in `CUSTOM_FPS`, as the stream menu's rate does.
pub(super) const FRAME_RATES: [u32; 7] = [30, 60, 90, 120, 144, 165, 240];
pub(super) const CUSTOM_FPS: std::ops::RangeInclusive<u32> = 10..=500;

/// Bitrate on mobile data's choices in kbps, Off first: Android's `mobile_bitrate_values`. It is
/// the profiles' `mobile_limit_kbps`, which the Profiles page sets to any value too.
pub(super) const MOBILE_BITRATES_KBPS: [u32; 8] = [0, 3_000, 5_000, 10_000, 15_000, 20_000, 30_000, 50_000];

/// The page lays the section list beside the rows from this width on; below it, chips.
const SIDE_LIST_FROM: f32 = 940.0;
const SIDE_LIST_W: f32 = 236.0;
const SIDE_INSET: f32 = 6.0;
const SIDE_ITEM_H: f32 = 44.0;
/// The width a row's control column takes, as on the other settings pages.
const CONTROL_W: f32 = 240.0;
/// The PC list in a test's row.
const TEST_PC_W: f32 = 150.0;

mod advanced_sections;
mod choices;
mod controller_section;
mod controls_sections;
pub(in crate::ui) mod ios;
mod rows;
mod tv;
mod view;
mod video_sections;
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

pub use choices::{pick_display_choice, FullscreenMode, DISPLAY_CHOICES};
pub use tv::{decoder_falling_behind_warning, fall_behind_warning, stream_may_fall_behind};
#[cfg(test)]
pub(crate) use choices::closest_fullscreen_mode;
pub(crate) use view::{
    simple_apply, simple_apply_row, simple_caps, simple_effective_hdr, simple_row_custom,
    simple_state, SimpleRow,
};
pub(super) use choices::{
    apply_preset, codec_name, display_choice, display_choice_name, display_scale_gate,
    display_scale_name, emulated_controller_name, enhancement_name, error_correction_name,
    fractional_vsync_applies, fractional_vsync_display_reason, hdr_format_name, host_display_name,
    preset_current, preset_label, preset_section, preset_value, reset_to_defaults, sharp_color,
    video_driver, Preview,
};
use super::settings_previews::{self, Mark, Picture};
pub(super) use rows::{
    network_test_pc, set_start_screen, set_vibration_choice,
    start_screen, test_pcs, value_text_for, vibration_choice,
    vibration_name, Rows, VIBRATION_CHOICES,
};
#[cfg(test)]
pub(super) use rows::{
    main_row, value_text, Vibration, ACTION_ROWS, ANDROID_KEYS, DESKTOP_MAIN, MAIN_KEYS,
};
pub(super) use view::SettingsView;
pub(super) use widgets::setting_row;

use choices::{
    back_button_name, controllers_name, decoder_name, emulated_controller_matches,
    enhancement_choice, lower_bitrate_name, mouse_name, no_results,
    offers_extended_emulated_controllers, picked_keys, preset_key, roaming_name, scrolling_name,
    sharp_color_name, short_edge_name, system_keys_name, unused_with, video_position_name,
    window_name, EMULATED_CONTROLLER_BASE, EMULATED_CONTROLLER_EXTENDED,
};
use rows::{
    audio_name, drawable_language_name, guide_hold_name, menu_combo_name,
    mobile_bitrate_name, network_grace_name, offline, reduce_motion_name,
    start_screen_name, stream_menu_button, test_pc_choice,
};
#[cfg(test)]
use rows::{stream_menu_button_choice, stream_menu_button_name};
use view::{found, search_id, search_words, section_index, simple_picture_name};
pub(in crate::ui) use view::{simple_hdr_name, simple_smoothness_name};
use widgets::{notice, section_chip, KEYS_IN_HAND};
#[cfg(test)]
use widgets::banner;

/// Borrowed state passed into the section-drawing submodules of [`Launcher::settings_rows`].
pub(super) struct SectionsCtx<'a, 'h> {
    pub(super) display: Display,
    pub(super) screen_keyboard: bool,
    pub(super) wayland: bool,
    pub(super) layered: bool,
    pub(super) open: &'static str,
    pub(super) vrr_offered: bool,
    pub(super) mobile_shown: bool,
    pub(super) jumbo_offered: bool,
    pub(super) mobile_limit: u32,
    pub(super) connection_pcs: &'a [&'h Host],
    pub(super) pace_pcs: &'a [&'h Host],
    pub(super) open_game: &'a Option<String>,
    pub(super) custom_size_on: &'a mut Option<Screen>,
    pub(super) custom_fps_on: &'a mut Option<Screen>,
    pub(super) confirm_reset: &'a mut bool,
    pub(super) test_pc: &'a mut Option<u64>,
    pub(super) game_info_keys: &'a mut nightjar_policy::game_info::job::Keys,
    pub(super) links: &'a mut Vec<(&'static str, Response)>,
    pub(super) reset_all: bool,
    pub(super) open_controllers: Option<bool>,
    pub(super) open_help: bool,
    /// Settings' Restart now, after a change to or from a Mac's Own Space.
    pub(super) restart: bool,
    pub(super) open_page: Option<Screen>,
    pub(super) open_hdr_calibration: bool,
    pub(super) hdr_calibration_summary: String,
    pub(super) probe_device: usize,
    pub(super) gpu_mode: bool,
    pub(super) ten_bit: bool,
    pub(super) auto_renderer: bool,
    pub(super) gpu_decoder_error: Option<String>,
    pub(super) fullscreen_modes: &'a [FullscreenMode],
    pub(super) hdr_display: bool,
    pub(super) hdr_display_probe: Option<fn() -> bool>,
    pub(super) hdr_probed: bool,
    pub(super) pin: &'a mut Option<crate::pin_ui::PinLock>,
    pub(super) sign_in: Option<bool>,
    pub(super) wake_relay: &'a WakeRelayView,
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
    let probe = (crate::platform_hooks::hooks().pyrowave_probe)(probe_device, ten_bit, auto_renderer);
    if probe.is_none() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    probe.and_then(Result::err)
}

impl Launcher {
    /// "More settings" was chosen: the fold opens or closes, and the choice is saved for the next
    /// start. Only this saves it; a link or a search result unfolds for its visit alone.
    fn toggle_more_settings(&mut self, commands: &mut Vec<Command>) {
        self.settings_view.toggle_rail();
        self.settings.settings_more_open = self.settings_view.rail_more;
        commands.push(Command::SaveSettings);
    }

    /// Escape or B on a settings page: closes the search first (leaves its field, then clears
    /// it). True when it did, so the page stays.
    pub(super) fn escape_search(&mut self) -> bool {
        if !matches!(self.screen, Screen::Settings | Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_)) {
            return false;
        }
        let view = &mut self.settings_view;
        if view.search_focused {
            // The rows take the focus the field gives up, so the D-pad carries on from there.
            (view.search_focused, view.focus_rows) = (false, true);
            view.to_top = true;
            return true;
        }
        if view.searching() || view.confirm_reset {
            view.query.clear();
            view.confirm_reset = false;
            view.to_top = true;
            return true;
        }
        false
    }

    pub(super) fn settings_page(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let layered = self.screen != Screen::Settings;
        // Debug only on request, while one of its settings is changed (here or in the layer being
        // edited), while it is open (a link led there) or while a search looks everywhere.
        let debug = self.settings_view.section == en("Debug") || self.settings_view.searching()
            || debug_listed(&self.settings, layered.then_some(&self.edit_overrides));
        let sections: Vec<&'static str> = SETTINGS_SECTIONS.into_iter()
            .filter(|s| !(layered && (*s == "App" || *s == "Recommended" || *s == "Advanced")) && (debug || *s != en("Debug")))
            .filter(|s| !(self.tv && tv::hides_section(s)))
            .collect();
        // The main settings keep their own section: a PC's, game's or profile's settings, which share
        // the view and open on Video, would otherwise leave it there with the list unfolded.
        if layered {
            self.settings_view.from_layered = true;
        } else if std::mem::take(&mut self.settings_view.from_layered) {
            self.settings_view.section = self.settings_view.main_section;
        }
        if !sections.contains(&self.settings_view.section) {
            // A page opened anew starts on its first section: Recommended on the main settings, the
            // few choices most people need, and Video on a PC's, game's or profile's.
            self.settings_view.section = sections[0];
        }
        if !layered {
            self.settings_view.main_section = self.settings_view.section;
        }
        // A page opened anew starts without the last visit's search; the section stays.
        if self.focus_screen && self.restore_key.is_none() {
            let view = &mut self.settings_view;
            view.query.clear();
            (view.confirm_reset, view.to_top) = (false, true);
            view.hdr_probed = false;
        }
        // Not under a dialog, which keeps the focus as long as it is open.
        if matches!(self.dialog, Dialog::None) && ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        // A changed search, typed or set, shows its results from the top, heading and all.
        if self.settings_view.query != self.settings_view.shown_query {
            self.settings_view.shown_query.clone_from(&self.settings_view.query);
            self.settings_view.to_top = true;
        }
        let to_top = if std::mem::take(&mut self.settings_view.to_top) { ToTop::Now } else { self.chrome_to_top() };
        let open = self.settings_view.section;
        self.page_scrolled = page_scroll(ui, ("settings", open), to_top, |ui| self.settings_body(ui, view, &sections, layered, commands));
    }

    /// What scrolls on a settings page. The side list stays in its place below the chrome while the
    /// rows go by, for as long as the window has the room for all of it.
    fn settings_body(&mut self, ui: &mut Ui, view: &View<'_>, sections: &[&'static str], layered: bool, commands: &mut Vec<Command>) {
        self.header(ui, view, commands);
        if layered {
            self.layer_header(ui);
        } else if let Some(profile) = self.active_profile().map(|p| p.name.clone()) {
            let manage = notice(ui, &trf("Streams on this network use the profile {}. The settings it changes win over the ones here.", &[&profile]), en("Manage profiles"));
            self.focus_item(&manage, "profiles-notice", false);
            if manage.clicked() {
                commands.push(Command::SaveSettings);
                self.open(Screen::Profiles);
                return;
            }
        }
        let wide = ui.available_width() >= SIDE_LIST_FROM;
        let page = ui.available_rect_before_wrap();
        let mut entries: Vec<(&'static str, Id)> = Vec::new();
        let mut side_bottom = page.top();
        let mut profiles = false;
        // On a narrow window: the chips that stand for the sections.
        let mut chips: Vec<Id> = Vec::new();
        let rows_rect = if wide {
            let height_id = Id::unique("settings-side-height");
            let height = ui.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(0.0);
            let view_top = ui.clip_rect().top() + chrome::PAGE_TOP;
            let fits = height <= ui.clip_rect().bottom() - view_top;
            let top = if fits { page.top().max(view_top) } else { page.top() };
            let list = Rect::from_min_max(Pos2::new(page.left(), top), Pos2::new(page.left() + SIDE_LIST_W, page.bottom()));
            let mut side = ui.new_child(UiBuilder::new().id_salt("settings-sections").max_rect(list).layout(Layout::top_down(Align::Min)));
            self.search_field(&mut side);
            side.add_space(space::M);
            (entries, profiles) = self.section_list(&mut side, sections, layered, commands);
            let drawn = side.min_rect().height();
            ui.data_mut(|d| d.insert_temp(height_id, drawn));
            side_bottom = page.top() + drawn;
            Rect::from_min_max(Pos2::new(page.left() + SIDE_LIST_W + space::XL, page.top()), page.max)
        } else {
            self.search_field(ui);
            ui.add_space(space::S);
            ui.horizontal_wrapped(|ui| {
                // The list's order on a wide window: the simple sections, More settings, then
                // Profiles (a page of its own, not a section) and the sections of detail.
                let open = layered || self.settings_view.rail_open();
                let mut toggled = false;
                for folded in [false, true] {
                    if folded && !layered {
                        if !self.settings_view.searching() {
                            let more = section_chip(ui, en("More settings"), false);
                            more.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, tr("More settings")));
                            self.focus_item(&more, "rail-more", false);
                            chips.push(more.id);
                            toggled = more.clicked();
                        }
                        if open {
                            let chip = chip(ui, "Profiles");
                            self.focus_item(&chip, "profiles-link", false);
                            chips.push(chip.id);
                            profiles = chip.clicked();
                        }
                    }
                    for name in sections.iter().filter(|s| if layered { !folded } else { rail_folded(s) == folded }) {
                        if folded && !open {
                            break;
                        }
                        let current = !self.settings_view.searching() && self.settings_view.section == *name;
                        let chip = section_chip(ui, name, current);
                        entries.push((*name, chip.id));
                        chips.push(chip.id);
                        if chip.clicked() {
                            self.settings_view.open(name);
                        }
                    }
                }
                if toggled {
                    self.toggle_more_settings(commands);
                }
            });
            ui.add_space(space::S);
            let rest = ui.available_rect_before_wrap();
            Rect::from_min_max(rest.min, page.max)
        };
        if profiles {
            commands.push(Command::SaveSettings);
            self.open(Screen::Profiles);
            return;
        }
        let mut column = ui.new_child(UiBuilder::new().id_salt("settings-rows").max_rect(rows_rect).layout(Layout::top_down(Align::Min)));
        // A row grows for its help only where no pointer aims at the rows (`settings_row`).
        let keys = !matches!(self.input_source, crate::input_source::InputSource::None);
        column.data_mut(|d| d.insert_temp(Id::unique(KEYS_IN_HAND), keys));
        let screen = self.screen;
        // Android's Presets, above the rows of a section they change; a PC's, game's or profile's
        // settings and a search have none.
        if !layered && !self.settings_view.searching() && preset_section(self.settings_view.section) {
            self.presets_row(&mut column);
        }
        self.settings_rows(&mut column, view, commands);
        // Neither child moved the page along: the rows and the list are what it holds.
        let bottom = column.min_rect().bottom().max(side_bottom);
        ui.advance_cursor_after_rect(Rect::from_min_max(page.min, Pos2::new(page.right(), bottom)));
        if self.screen == screen {
            if std::mem::take(&mut self.settings_view.focus_rows)
                && let Some(&(_, entry)) = entries.iter().find(|&&(name, _)| name == self.settings_view.section) {
                    ui.memory_mut(|m| m.request_focus(entry));
                }
            self.left_to_sections(ui, rows_rect, &entries);
            if !wide {
                self.chips_to_rows(ui, rows_rect, &chips, &entries);
            }
        }
    }

    /// On a narrow window the sections are chips above the rows, and egui's arrow search (a cone of
    /// 45° either side) finds no row under a chip at the left, nor a chip over a row's control at
    /// the right: Down stayed on the chip or skipped to a full-width row at the end, and Up went
    /// past the chips to the search or the chrome. Down from a chip goes to the first row, and Up
    /// from the rows that passed over the chips goes to the open section's chip.
    fn chips_to_rows(&mut self, ui: &Ui, rows: Rect, chips: &[Id], entries: &[(&'static str, Id)]) {
        if egui::Popup::is_any_open(ui.ctx()) {
            self.settings_view.vertical_from = None;
            return;
        }
        let focused = ui.memory(|m| m.focused());
        let rect = |id: Id| ui.ctx().read_response(id).map(|r| r.rect);
        if let Some((from, down)) = self.settings_view.vertical_from.take() {
            let open = entries.iter().find(|&&(name, _)| name == self.settings_view.section);
            // Down from a chip goes on to another chip, or else to the first row: egui stays put or
            // takes a full-width row further down (a section's "More … settings"), past the rest.
            if down && focused.is_none_or(|id| id == from || !chips.contains(&id)) {
                // The first row takes it next frame.
                self.settings_view.focus_rows = true;
                ui.ctx().request_repaint();
            } else if !down
                && let Some(&(_, entry)) = open
                && focused.is_none_or(|id| id != from && !chips.contains(&id) && rect(id).is_none_or(|r| !rows.contains(r.center())))
            {
                ui.memory_mut(|m| m.request_focus(entry));
                ui.ctx().request_repaint();
            }
        }
        let pressed = |key: Key| {
            ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && !modifiers.any())))
        };
        let Some(id) = focused else { return };
        if pressed(Key::ArrowDown) && chips.contains(&id) {
            self.settings_view.vertical_from = Some((id, true));
            ui.ctx().request_repaint();
        } else if pressed(Key::ArrowUp) && rect(id).is_some_and(|r| rows.contains(r.center())) {
            self.settings_view.vertical_from = Some((id, false));
            ui.ctx().request_repaint();
        }
    }

    /// Presets: Android's chips for one-tap sets of resolution, frame rate and bitrate, the one
    /// the settings are marked, else the value says Custom as strongly as the label. A chip asks
    /// before it replaces them (`Dialog::ConfirmPreset`). The chips are one line beside the label
    /// where the row has room for both and under it where it has not: one line while they fit,
    /// then two lines of two with shared columns as on a phone, then a chip a line.
    fn presets_row(&mut self, ui: &mut Ui) {
        /// The least the label keeps beside the chips.
        const LABEL_MIN: f32 = 120.0;
        let vrr_offered = self.vrr_offered();
        let chosen = presets::chosen(&preset_current(&self.settings, vrr_offered));
        let value = chosen.map_or_else(|| tr("Custom").to_owned(), preset_value);
        let mut asked = None;
        group_row(ui, |ui| {
            // The chips' widths decide where they go, and beside the label they end at the row's
            // right edge: a wider row would widen the whole page of rows below it. The widths are
            // the last frame's, their labels' before the first.
            const N: usize = Preset::ALL.len();
            let chips_id = Id::unique("settings-preset-chips");
            let wide = ui.data(|d| d.get_temp::<[f32; N]>(chips_id)).unwrap_or_else(|| {
                let font = semibold(text::CAPTION);
                Preset::ALL.map(|p| ui.painter().layout_no_wrap(tr(preset_label(p)).to_owned(), font.clone(), Color32::WHITE).size().x + 40.0)
            });
            let gap = ui.spacing().item_spacing.x;
            let room = ui.available_width();
            let line = wide.iter().sum::<f32>() + (N.saturating_sub(1) as f32) * gap;
            let col0 = wide.iter().step_by(2).copied().fold(0.0f32, f32::max);
            let col1 = wide.iter().skip(1).step_by(2).copied().fold(0.0f32, f32::max);
            let columns = (col0, col1);
            let beside = room - gap - line >= LABEL_MIN;
            let per_line = if line <= room { N } else if columns.0 + gap + columns.1 <= room { 2 } else { 1 };
            let label = |ui: &mut Ui, width: f32| {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(tr("Presets")).font(semibold(text::BODY)).color(ON_SURFACE));
                    // No preset: the settings are the player's own.
                    let words = RichText::new(value.as_str());
                    ui.label(if chosen.is_some() { words.font(regular(text::CAPTION)).color(ON_SURFACE_VARIANT) } else { words.font(semibold(text::CAPTION)).color(ON_SURFACE) });
                });
            };
            let mut measured = wide;
            let mut chip = |ui: &mut Ui, at: usize| {
                let preset = Preset::ALL[at];
                let chip = section_chip(ui, preset_label(preset), chosen == Some(preset));
                name_for_readers(ui, &chip, preset_label(preset), en("One-tap sets of resolution, frame rate and bitrate."));
                self.focus_item(&chip, preset_key(preset), false);
                measured[at] = chip.rect.width();
                if chip.clicked() {
                    asked = Some(preset);
                }
            };
            if beside {
                ui.horizontal(|ui| {
                    ui.set_min_height(design_tokens::SIZE_ROW_HEIGHT - 2.0 * 8.0);
                    label(ui, room - gap - line);
                    for at in 0..N {
                        chip(ui, at);
                    }
                });
            } else {
                label(ui, room);
                ui.add_space(space::XS);
                ui.spacing_mut().item_spacing.y = gap;
                for first in (0..N).step_by(per_line) {
                    ui.horizontal(|ui| {
                        for at in first..(first + per_line).min(N) {
                            chip(ui, at);
                            // Multi-line grid of two: the second chips start under each other.
                            if per_line == 2 && at == first && at + 1 < N {
                                ui.add_space(columns.0 - wide[first]);
                            }
                        }
                    });
                }
            }
            if measured.iter().zip(&wide).any(|(now, before)| (now - before).abs() > 0.5) {
                ui.data_mut(|d| d.insert_temp(chips_id, measured));
                ui.ctx().request_repaint();
            }
        });
        if let Some(preset) = asked {
            self.dialog = Dialog::ConfirmPreset(preset);
            self.focus_dialog = true;
        }
    }

    /// Left from a control in the rows goes to the open section's entry in the list (its chip
    /// on a narrow window), never to whatever egui's nearest-widget search finds above, such as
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
        let in_rows = |id: Id| rect(id).is_some_and(|r| rows.contains(r.center()));
        if let Some((from, from_rect)) = self.settings_view.left_from.take() {
            let open = entries.iter().find(|&&(name, _)| name == self.settings_view.section);
            // In the same row: beside the control focus left, not above or below it.
            let same_row = |id: Id| in_rows(id) && rect(id).is_some_and(|r| r.top() < from_rect.bottom() && from_rect.top() < r.bottom());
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
            self.settings_view.left_from = rect(from).map(|r| (from, r));
            // The frame that corrects the move, even when nothing else asks for one.
            ui.ctx().request_repaint();
        }
    }

    /// The open section's rows, or every row the search finds.
    fn settings_rows(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let display = self.display;
        let (screen_keyboard, wayland) = (self.screen_keyboard, self.wayland);
        let layered = self.screen != Screen::Settings;
        let searching = self.settings_view.searching();
        let open = self.settings_view.section;
        let mut links: Vec<(&str, Response)> = Vec::new();
        let inherited = self.inherited_settings.clone();
        let overrides = &mut self.edit_overrides;
        let own = match self.screen {
            Screen::HostSettings(_) => en("For this PC"),
            Screen::ProfileSettings(_) => en("In this profile"),
            _ => en("For this game"),
        };
        let style = crate::glyphs::Style::of(view.pads);
        // Coming back from a sub-page, the link that opened it takes focus instead.
        let focus_first = self.focus_screen && self.restore_key.is_none();
        if focus_first {
            self.focus_screen = false;
        }
        let focus_first = focus_first || self.settings_view.focus_rows;
        let mut rows = Rows {
            layer: layered.then_some((&inherited, overrides)),
            sources: &self.inherited_from,
            own,
            words: search_words(&self.settings_view.query),
            open,
            section: "",
            group: "",
            heading: None,
            found: [0; SECTION_COUNT],
            shown: true,
            more: self.settings_view.more,
            mains: 0,
            past_fold: false,
            folded: 0,
            fold: None,
            fold_at: None,
            toggled: None,
            focus_first,
            reset_drawn: Vec::new(),
            defaults: default_settings(),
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
            custom_reset: None,
            preview: None,
            tv: self.tv,
            ios: self.ios,
        };
        let screen = self.screen;
        // Variable refresh rate needs tearing on Windows: where the swap chain can't, the row is not
        // drawn and the rows that apply without VRR are.
        let vrr_offered = Self::vrr_offered_for(self.tearing_supported);
        // Bitrate on mobile data is the profiles' cap, for every stream: on the main settings, once
        // this device was on mobile data or a cap is set (Android's mobileBitrateShown).
        let mut mobile_limit = self.profiles.mobile_limit_kbps;
        let mobile_shown = !layered && (self.network.kind(&self.profiles.home_wifi) == crate::network_types::Kind::Mobile || mobile_limit > 0);
        // Jumbo video packets are shown only where a saved PC offers more than stock packets.
        let jumbo_offered = !layered && view.hosts.list.iter().any(|h| {
            h.info.as_ref().is_some_and(|i| i.capabilities.max_video_packet() > 0)
        });
        // The tests a PC's own page runs on that PC and the main settings on a paired one.
        let connection_pcs = test_pcs(screen, view.hosts, |_| true);
        let pace_pcs = test_pcs(screen, view.hosts, |h| h.info.as_ref().is_some_and(|i| i.pyrowave_burst_probe) || h.record.pace.is_some());
        let open_game = self.open_game.as_ref().map(|g| g.title.clone());
        let (custom_size_on, custom_fps_on) = (&mut self.custom_size, &mut self.custom_fps);
        let confirm_reset = &mut self.settings_view.confirm_reset;
        let test_pc = &mut self.settings_view.test_pc;
        let game_info_keys = &mut self.game_info_keys;
        let s = if layered { &mut self.edit_settings } else { &mut self.settings };
        let before = s.clone();
        let (mut reset_all, mut clear_search) = (false, false);
        // A page the rows open: Controller buttons (with the test on or off), Help, About, the
        // latency benchmark.
        let (mut open_controllers, mut open_help) = (None, false);
        let mut restart = false;
        let mut open_page: Option<Screen> = None;
        let open_hdr_cal;
        {
            if searching {
                ui.label(RichText::new(trf("Results for “{}”", &[&self.settings_view.query.trim()])).font(semibold(text::SECTION)).color(PAPER));
            } else {
                // Under a layer's own title and notice, the section is one step down.
                let size = if layered { text::SECTION } else { chrome::PAGE_TITLE };
                ui.label(RichText::new(tr(open)).font(semibold(size)).color(PAPER));
            }
            ui.add_space(space::M);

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
            // A TV has no GPU decoder to ask (its PyroWave streams as Automatic).
            let gpu_decoder_error = if s.codec.is_pyrowave() && !self.tv {
                run_gpu_probe(ui, probe_device, gpu_mode, ten_bit, auto_renderer)
            } else {
                None
            };

            let mut ctx = SectionsCtx {
                display,
                screen_keyboard,
                wayland,
                layered,
                open,
                vrr_offered,
                mobile_shown,
                jumbo_offered,
                mobile_limit,
                connection_pcs: &connection_pcs,
                pace_pcs: &pace_pcs,
                open_game: &open_game,
                custom_size_on,
                custom_fps_on,
                confirm_reset,
                test_pc,
                game_info_keys,
                links: &mut links,
                reset_all,
                open_controllers,
                open_help,
                restart,
                open_page,
                open_hdr_calibration: false,
                hdr_calibration_summary: hdr_calibration::summary_for_display(
                    &self.hdr_calibration_store,
                    &self.current_display_id,
                ),
                probe_device,
                gpu_mode,
                ten_bit,
                auto_renderer,
                gpu_decoder_error,
                fullscreen_modes: &self.fullscreen_modes,
                hdr_display: self.hdr_display,
                hdr_display_probe: self.hdr_display_probe,
                hdr_probed: self.settings_view.hdr_probed,
                pin: &mut self.pin,
                sign_in: self.sign_in,
                wake_relay: &self.wake_relay,
                update_status: &self.update_status,
                screen,
                style,
            };
            video_sections::draw_video_sections(ui, view, s, &mut rows, &mut ctx);
            controls_sections::draw_controls_sections(ui, view, commands, s, &mut rows, &mut ctx);
            advanced_sections::draw_advanced_sections(ui, commands, s, &mut rows, &mut ctx);
            mobile_limit = ctx.mobile_limit;
            reset_all = ctx.reset_all;
            open_controllers = ctx.open_controllers;
            open_help = ctx.open_help;
            restart = ctx.restart;
            open_page = ctx.open_page;
            open_hdr_cal = ctx.open_hdr_calibration;
            self.hdr_display = ctx.hdr_display;
            self.settings_view.hdr_probed = ctx.hdr_probed;
            rows.finish(ui);

            if searching && rows.found.iter().sum::<usize>() == 0 {
                clear_search = no_results(ui, self.settings_view.query.trim());
            }
            ui.add_space(space::XL);
        }
        if clear_search {
            self.settings_view.query.clear();
            self.settings_view.to_top = true;
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        if reset_all {
            *s = reset_to_defaults(s);
            (*custom_size_on, *custom_fps_on) = (None, None);
            if self.sign_in == Some(true) {
                commands.push(Command::SetSignIn(false));
            }
        }
        if *s != before {
            self.settings_dirty = true;
        }
        // The Window row moves the launcher's own window at once, as Fullscreen moves a stream's;
        // the other rows wait for the page to close. A PC's, game's or profile's Window value is
        // theirs alone and acts when it streams.
        if !layered && (s.window_mode != before.window_mode || s.windowed_launcher != before.windowed_launcher || s.wake_relay != before.wake_relay) {
            commands.push(Command::SaveSettings);
        }
        // Switching it is how to ask a PC again that refused it before.
        if sharp_color(s) != sharp_color(&before) {
            commands.push(Command::AskFullChromaAgain);
        }
        if mobile_limit != self.profiles.mobile_limit_kbps {
            self.profiles.mobile_limit_kbps = mobile_limit;
            commands.push(Command::SaveProfiles);
        }
        if searching && rows.found != self.settings_view.found {
            ui.ctx().request_repaint();
        }
        if let Some(at) = rows.toggled {
            self.settings_view.more[at] = !self.settings_view.more[at];
        }
        self.settings_view.found = rows.found;
        self.settings_view.drawn = rows.drawn;
        // Still waiting when no row was drawn to take it.
        self.settings_view.focus_rows &= rows.focus_first;
        for (key, response) in links {
            self.focus_item(&response, key, false);
        }
        if let Some(test) = open_controllers {
            self.controller_test = test;
            commands.push(Command::ControllerSettings);
        }
        if open_help {
            commands.push(Command::SaveSettings);
            self.open(Screen::Help);
        }
        if restart {
            commands.push(Command::RestartNightjar);
        }
        if let Some(page) = open_page {
            commands.push(Command::SaveSettings);
            self.open(page);
        }
        if open_hdr_cal {
            commands.push(Command::SaveSettings);
            self.open_hdr_calibration();
        }
    }

    /// Settings at one of its sections with the focus on its rows: a game's page opens the controller editor so.
    pub fn open_settings_section(&mut self, section: &'static str) {
        self.open_settings();
        self.settings_view.open(section);
        self.settings_view.focus_rows = true;
    }
}

#[cfg(test)]
mod tests;
