//! Settings row collector (`Rows`), value formatters, key tier tables, and test-PC selectors.

use super::*;

pub(super) fn network_grace_name(seconds: u32) -> String {
    if seconds == 0 {
        tr("Off").to_owned()
    } else {
        trf("{} s", &[&seconds])
    }
}

pub(super) fn screen_timeout_name(minutes: u32) -> String {
    if minutes == 0 {
        tr("Always on").to_owned()
    } else {
        trf("Turn off after {} minutes without input", &[&minutes])
    }
}

pub(super) fn mobile_bitrate_name(kbps: u32) -> String {
    if kbps == 0 {
        tr("Off").to_owned()
    } else {
        megabits(kbps)
    }
}

pub(super) use crate::strings::megabits;

/// Which rows the page drew last, and since when each has been there.
#[derive(Clone, Default)]
struct Drawn {
    page: Option<Id>,
    pass: u64,
    rows: std::collections::HashMap<&'static str, (u64, f64)>,
}

/// How far the row `id` has faded in (1 is all of it). A row that another setting brings fades in
/// where it stands; a page, a fold or a search that opens shows its rows at once.
pub(super) fn arrival(ctx: &egui::Context, page: Id, id: &'static str) -> f32 {
    /// What a row starts from: never blank, not even for a frame.
    const FROM: f32 = 0.3;
    let (pass, now) = (ctx.cumulative_pass_nr(), ctx.input(|i| i.time));
    let fade = f64::from(design_tokens::MOTION_AMBIENT_MS) / 1000.0;
    let age = ctx.data_mut(|d| {
        let drawn = d.get_temp_mut_or_default::<Drawn>(Id::unique("settings rows drawn"));
        if drawn.page != Some(page) || drawn.pass + 1 < pass {
            *drawn = Drawn {
                page: Some(page),
                ..Default::default()
            };
        }
        // The first pass of a page has no row before it to compare with.
        let opening = drawn.rows.values().all(|(seen, _)| *seen == pass);
        drawn.pass = pass;
        let since = match drawn.rows.get(id) {
            Some((seen, since)) if seen + 1 >= pass => *since,
            _ if opening => f64::NEG_INFINITY,
            _ => now,
        };
        drawn.rows.insert(id, (pass, since));
        now - since
    });
    if age >= fade || !spring::motion(ctx) {
        return 1.0;
    }
    ctx.request_repaint();
    egui::lerp(FROM..=1.0, (age / fade) as f32)
}

/// "When Nightjar opens" as the two keys it is kept in make it ([`StartScreen::from_saved`]).
pub(in crate::ui) fn start_screen(s: &Settings) -> StartScreen {
    use crate::config::OpenOnStart;
    let open = match s.open_on_start {
        OpenOnStart::Pcs => "pcs",
        OpenOnStart::Last => "last",
        OpenOnStart::Chosen => "chosen",
    };
    StartScreen::from_saved(open, s.console_home)
}

/// Saves a "When Nightjar opens" choice into its two keys ([`StartScreen::to_saved`]).
pub(in crate::ui) fn set_start_screen(s: &mut Settings, screen: StartScreen) {
    use crate::config::OpenOnStart;
    let (open, console_home) = screen.to_saved(s.console_home);
    s.open_on_start = match open {
        "last" => OpenOnStart::Last,
        "chosen" => OpenOnStart::Chosen,
        _ => OpenOnStart::Pcs,
    };
    s.console_home = console_home;
}

/// A "When Nightjar opens" choice as the list says it: A chosen game by the game's title once one
/// was chosen.
pub(super) fn start_screen_name(screen: StartScreen, game: Option<&str>) -> String {
    use crate::config::OpenOnStart;
    match (screen, game) {
        (StartScreen::Home, _) => tr("Home").to_owned(),
        (StartScreen::Pcs, _) => tr(OpenOnStart::Pcs.label()).to_owned(),
        (StartScreen::Last, _) => tr(OpenOnStart::Last.label()).to_owned(),
        (StartScreen::Chosen, Some(title)) => title.to_owned(),
        (StartScreen::Chosen, None) => tr(OpenOnStart::Chosen.label()).to_owned(),
    }
}

/// How long Guide is held to open the stream menu, as the settings show it: Off, or "1.5 s".
pub(in crate::ui) fn guide_hold_name(ms: u32) -> String {
    if ms == 0 {
        return tr("Off").to_owned();
    }
    let seconds = format!("{}", f64::from(ms) / 1000.0);
    let seconds = if crate::strings::current().decimal_comma() {
        seconds.replace('.', ",")
    } else {
        seconds
    };
    trf("{} s", &[&seconds])
}

pub(super) fn sound_buffer_name(choice: nightjar_policy::audio_reserve::SoundBuffer) -> String {
    match choice.floor_ms() {
        0 => tr("Automatic").to_owned(),
        ms => trf("{} ms", &[&ms]),
    }
}

pub(super) fn audio_name(channels: AudioChannels) -> &'static str {
    match channels {
        AudioChannels::Stereo => tr("Stereo"),
        AudioChannels::Surround51 => tr("5.1 surround"),
        AudioChannels::Surround71 => tr("7.1 surround"),
        AudioChannels::Surround714 => tr("7.1.4 surround"),
    }
}

pub(super) fn language_name(language: Language) -> &'static str {
    crate::strings::chosen(language)
        .map_or_else(|| tr("System default"), crate::strings::Lang::name)
}

/// [`language_name`], or the English name where the loaded fonts lack its letters: they hold
/// the system font of the language in use only, so a Russian menu cannot draw 日本語.
pub(super) fn drawable_language_name(ui: &egui::Ui, language: Language) -> &'static str {
    let name = language_name(language);
    let font = egui::FontId::proportional(crate::theme::text::BODY);
    match crate::strings::chosen(language) {
        Some(lang) if !ui.ctx().fonts_mut(|f| f.has_glyphs(&font, name)) => lang.english_name(),
        _ => name,
    }
}

pub(super) fn reduce_motion_name(mode: ReduceMotion) -> &'static str {
    match mode {
        ReduceMotion::System => tr("Follow system"),
        ReduceMotion::Reduce => tr("Reduce"),
        ReduceMotion::Full => tr("Full motion"),
    }
}

/// The Control Center combo's name: Unset, or its buttons as the connected controller names them.
pub(in crate::ui) fn menu_combo_name(
    combo: crate::config::GamepadMenuCombo,
    style: crate::glyphs::Style,
) -> String {
    match (combo, combo.quit()) {
        (crate::config::GamepadMenuCombo::Unset, _) => tr("Unset").to_owned(),
        (_, Some(quit)) => style.quit_combo(quit),
        (_, None) => style.chord(&[style.start(), style.select()]),
    }
}

/// What a row shows for its value, as its control says it: the default beside a Reset, and the
/// value a PC's or game's own setting stands in for.
#[cfg(test)]
pub(in crate::ui) fn value_text(
    key: &str,
    s: &Settings,
    display: &Display,
    style: crate::glyphs::Style,
) -> String {
    value_text_for(key, s, display, style, false)
}

/// Like [`value_text`], applying TV display fallbacks when `tv` is true.
pub(in crate::ui) fn value_text_for(
    key: &str,
    s: &Settings,
    display: &Display,
    style: crate::glyphs::Style,
    tv: bool,
) -> String {
    match key {
        "open_on_start" | "console_home" => start_screen_name(start_screen(s), None),
        "simple_smoothness" => tr(simple_smoothness_name(s.simple_smoothness)).to_owned(),
        "simple_picture" => tr(simple_picture_name(s.simple_picture)).to_owned(),
        "simple_hdr" => tr(simple_hdr_name(simple_effective_hdr(s))).to_owned(),
        "controllers" | "multi_controller" => tr(controllers_name(Controllers::from_saved(
            s.controllers,
            s.multi_controller,
        )))
        .to_owned(),
        "lower_bitrate" => tr(lower_bitrate_name(s.lower_bitrate)).to_owned(),
        "back_opens_menu" | "back_as_guide" => tr(back_button_name(BackButton::from_saved(
            s.back_opens_menu,
            s.back_as_guide,
        )))
        .to_owned(),
        "native_touchpad" | "exclusive_trackpad" if cfg!(target_os = "macos") => {
            tr(trackpad_name((s.native_touchpad, s.exclusive_trackpad))).to_owned()
        }
        "capture_system_keys" | "system_keys_fullscreen_only" => tr(system_keys_name(
            SystemKeys::from_saved(s.capture_system_keys, s.system_keys_fullscreen_only),
        ))
        .to_owned(),
        "client_roaming" | "roaming_metered" => tr(roaming_name(Roaming::from_saved(
            s.client_roaming,
            s.roaming_metered,
        )))
        .to_owned(),
        "play_audio_on_host" | "mute_audio" => tr(sound_destination_name(
            SoundDestination::from_saved(s.play_audio_on_host, s.mute_audio),
        ))
        .to_owned(),
        "prefer_yuv444" => sharp_color_name(sharp_color(s)).to_owned(),
        "vrr" | "vrr_tear_free" => vrr_choice_name(vrr_choice(s)).to_owned(),
        "align_video_top" => video_position_name(s.align_video_top).to_owned(),
        "width" | "height" | "native_scale" if s.width == 0 || s.height == 0 => {
            let scale = crate::stream_types::normalize_native_scale(s.native_scale);
            if scale == 100 {
                trf("Native ({} × {})", &[&display.width, &display.height])
            } else {
                let (w, h) = crate::stream_types::scaled_native_resolution(*display, scale);
                trf("Native {}% ({} × {})", &[&scale, &w, &h])
            }
        }
        "width" | "height" | "native_scale" => trf("{} × {}", &[&s.width, &s.height]),
        "fps" if s.fps == 0 => trf("Display ({} Hz)", &[&(display.refresh_hz.round() as u32)]),
        "fps" => trf("{} fps", &[&s.fps]),
        "bitrate_kbps" => super::bitrate::value(s, *display, tv),
        "adaptive_quality" => tr(s.adaptive_quality.label()).to_owned(),
        "quality_min_short_edge" => short_edge_name(s.quality_min_short_edge),
        "quality_min_fps" => trf("{} fps", &[&s.quality_min_fps]),
        "codec" => codec_name(s.codec).to_owned(),
        "upscaling" => tr(s.upscaling.label()).to_owned(),
        "upscale_sharpness" => format!("{}%", s.upscale_sharpness),
        "decoder" => decoder_name(s.decoder).to_owned(),
        "renderer" => tr(s.renderer.label()).to_owned(),
        "graphics_card" => tr(s.graphics_card.label()).to_owned(),
        "display_output" => tr(s.display_output.label()).to_owned(),
        "amd_low_latency_decode" => tr(s.amd_low_latency_decode.label()).to_owned(),
        "steam_controller_direct" => tr(s.steam_controller_direct.label()).to_owned(),
        "pyrowave_decoder" => tr(s.pyrowave_decoder.label()).to_owned(),
        "native_decoding" => tr(s.native_decoding.label()).to_owned(),
        "window_mode" => window_name(s.window_mode).to_owned(),
        "video_scaling" => tr(s.video_scaling.label()).to_owned(),
        "screen_timeout_minutes" => screen_timeout_name(nightjar_policy::screen_rest::choice_min(
            s.screen_timeout_minutes,
        )),
        "host_display" => tr(display_choice_name(display_choice(s, true))).to_owned(),
        "virtual_display_scale" => format!("{}%", s.virtual_display_scale),
        "virtual_display_dpi" => display_scale_name(s.virtual_display_dpi),
        "frame_pacing" => tr(s.frame_pacing.label()).to_owned(),
        "mouse_mode" => mouse_name(super::tv::effective_tv_mouse_mode(tv, s.mouse_mode)).to_owned(),
        "mouse_speed" => format!("{}%", s.mouse_speed),
        "scroll_speed" => format!("{}%", s.scroll_speed),
        "mouse_emulation_sensitivity" => format!("{}%", s.mouse_emulation_sensitivity),
        "emulated_controller" => emulated_controller_name(&s.emulated_controller).to_owned(),
        "deadzone" => format!("{}%", s.deadzone),
        "stick_outer_deadzone" => format!("{}%", s.stick_outer_deadzone),
        "trigger_deadzone" => format!("{}%", s.trigger_deadzone),
        "gamepad_quit_combo" => style.quit_combo(s.gamepad_quit_combo),
        "gamepad_menu_combo" => menu_combo_name(s.gamepad_menu_combo, style),
        "gyro_button" => gyro_button_name(s.gyro_button).to_owned(),
        "siri_remote_use" => tr(crate::config::siri_remote_use_label(s.siri_remote_use)).to_owned(),
        "rumble_feel" => tr(crate::config::rumble_feel_label(s.rumble_feel)).to_owned(),
        "client_command_start" if !s.client_command_start.is_empty() => {
            s.client_command_start.clone()
        }
        "client_command_end" if !s.client_command_end.is_empty() => s.client_command_end.clone(),
        "client_command_start" | "client_command_end" => tr("Not set").to_owned(),
        "stream_menu_buttons" if s.stream_menu_buttons.is_empty() => tr("Default").to_owned(),
        "stream_menu_buttons" => s
            .stream_menu_buttons
            .iter()
            .map(|(key, id)| format!("{}: {}", key.cap(), stream_menu_button_name(Some(id))))
            .collect::<Vec<_>>()
            .join(", "),
        "gamepad_radial_wheel_button" => tr(crate::config::radial_wheel_button_label(
            s.gamepad_radial_wheel_button,
        ))
        .to_owned(),
        "radial_wheel_slots" if s.radial_wheel_slots.is_empty() => tr("Default").to_owned(),
        "radial_wheel_slots" => tr("Custom").to_owned(),
        "controller_button_combos" => {
            let count = nightjar_policy::controller::pad_combo::PadCombos::parse_lenient(
                &s.controller_button_combos,
            )
            .entries()
            .len();
            match count {
                0 => tr("None").to_owned(),
                1 => tr("1 combination").to_owned(),
                n => trf("{} combinations", &[&n]),
            }
        }
        "analog_scrolling" => scrolling_name(s.analog_scrolling).to_owned(),
        "guide_hold_ms" => guide_hold_name(s.guide_hold_ms),
        "audio" => audio_name(super::tv::audio_channels(tv, s.audio)).to_owned(),
        "sound_buffer" => sound_buffer_name(s.sound_buffer),
        "sound_period" => tr(s.sound_period.label()).to_owned(),
        "sound_quality" => tr(s.sound_quality.label()).to_owned(),
        "audio_output_device" if s.audio_output_device.is_empty() => {
            tr("System default").to_owned()
        }
        "audio_output_device" => s.audio_output_device.clone(),
        "mic_echo_cancel" => tr(s.mic_echo_cancel.label()).to_owned(),
        "mic_gain" => format!("{}%", s.mic_gain),
        "mic_input_device" if s.mic_input_device.is_empty() => tr("System default").to_owned(),
        "mic_input_device" => s.mic_input_device.clone(),
        "mic_input_channel" if s.mic_input_channel == 0 => tr("Automatic").to_owned(),
        "mic_input_channel" => trf("Input {}", &[&s.mic_input_channel]),
        "overlay" | "overlay_mode" if s.overlay => {
            tr(super::tv::overlay_mode(tv, s.overlay_mode).label()).to_owned()
        }
        "overlay" | "overlay_mode" => tr("Off").to_owned(),
        "overlay_position" => tr(s.overlay_position.label()).to_owned(),
        "overlay_size" => overlay_size_name(s.overlay_size),
        "overlay_panel_opacity" => format!("{}%", s.overlay_panel_opacity),
        "compact_overlay_metrics" => overlay_metrics_name(s.compact_overlay_metrics),
        "second_screen_width" | "second_screen_height" if s.second_screen_width == 0 => {
            tr("Second screen’s own size").to_owned()
        }
        "second_screen_width" | "second_screen_height" => trf(
            "{} × {}",
            &[&s.second_screen_width, &s.second_screen_height],
        ),
        "network_grace_ms" => network_grace_name(
            nightjar_policy::recovery::network_grace_choice_s(s.network_grace_ms),
        ),
        "error_correction" => error_correction_name(s.error_correction),
        "hdr_format" => hdr_format_name(s.hdr_format),
        "frame_generation" => tr(s.frame_generation.label()).to_owned(),
        "rtx_hdr" => enhancement_name(s.rtx_hdr),
        "rtx_video" => enhancement_name(s.rtx_video),
        "language" => language_name(s.language).to_owned(),
        "ui_zoom" => {
            if s.ui_zoom == 0 {
                tr("Auto (follows the screen)").to_owned()
            } else {
                format!("{}%", crate::config::nearest_zoom(s.ui_zoom))
            }
        }
        "control_center_favorites" if s.control_center_favorites.is_empty() => {
            tr("Default").to_owned()
        }
        "control_center_favorites" => tr("Custom").to_owned(),
        "control_center_scale" => {
            if s.control_center_scale == 0 {
                tr("Auto (follows Interface scale)").to_owned()
            } else {
                format!(
                    "{}%",
                    crate::config::nearest_control_center_scale(s.control_center_scale)
                )
            }
        }
        "reduce_motion" => reduce_motion_name(s.reduce_motion).to_owned(),
        "theme" => tr(s.theme.label()).to_owned(),
        "home_card_size" => tr(s.home_card_size.label()).to_owned(),
        "duo_rail_right" => if s.duo_rail_right {
            tr("Right")
        } else {
            tr("Left")
        }
        .to_owned(),
        "mobile_bitrate_kbps" => mobile_bitrate_name(s.mobile_bitrate_kbps),
        "stream_orientation" => tr(super::ios::orientation_name(s.stream_orientation)).to_owned(),
        "shortcut_panel" => s.shortcut_panel.as_ref().map_or_else(
            || tr("Off").to_owned(),
            |p| {
                if p.enabled() {
                    p.active()
                        .map_or_else(|| tr("Off").to_owned(), |l| l.name.clone())
                } else if p.needs_runtime() {
                    "Apple Pencil".to_owned()
                } else {
                    tr("Off").to_owned()
                }
            },
        ),
        "touch_mode" => tr(super::ios::touch_mode_name(s.touch_mode)).to_owned(),
        "three_finger_tap" => tr(super::ios::finger_tap_name(s.three_finger_tap)).to_owned(),
        "four_finger_tap" => tr(super::ios::finger_tap_name(s.four_finger_tap)).to_owned(),
        "hdr_white_nits" => trf("{} nits", &[&s.hdr_white_nits]),
        "osc_opacity" => format!("{}%", s.osc_opacity),
        "osc_scale" => format!("{}%", s.osc_scale),
        "osc_stick_mode" => tr(super::ios::osc_stick_mode_name(s.osc_stick_mode)).to_owned(),
        "audio_haptics_scene" => {
            tr(super::ios::audio_haptics_scene_name(s.audio_haptics_scene)).to_owned()
        }
        "audio_haptics_target" => tr(super::ios::audio_haptics_target_name(
            s.audio_haptics_target,
        ))
        .to_owned(),
        "audio_haptics_intensity" => format!("{}%", s.audio_haptics_intensity),
        "ui_sounds" => if s.ui_sounds { tr("On") } else { tr("Off") }.to_owned(),
        "work_shortcut_mode" => tr(s.work_shortcut_mode.label()).to_owned(),
        "macos_command_key" => tr(s.macos_command_key.label()).to_owned(),
        // The rest are switches.
        _ => match s.bool_field(key) {
            Some(true) => tr("On").to_owned(),
            Some(false) => tr("Off").to_owned(),
            None => String::new(),
        },
    }
}

/// The main rows of each section, as `client/app/src/main/res/values/settings_tiers.xml` lists them
/// by Android preference key, in Android section order. A test keeps the two equal.
pub(in crate::ui) const MAIN_KEYS: [(&str, &[&str]); SECTION_COUNT - 1] = [
    (
        "essentials",
        &[
            "simple_smoothness",
            "simple_picture",
            "simple_screen",
            "simple_hdr",
            "simple_back_to_recommended",
        ],
    ),
    (
        "video",
        &[
            "list_resolution",
            "list_fps",
            "seekbar_bitrate_kbps",
            "checkbox_enable_hdr",
        ],
    ),
    (
        "display",
        &[
            "video_scaling",
            "stream_orientation",
            "screen_timeout_minutes",
            "checkbox_vrr",
            "frame_pacing",
        ],
    ),
    (
        "controller",
        &[
            "controllers",
            "controller_players",
            "controller_button_mapping",
            "controller_test",
            "cover_controls",
            "list_rumble_feel",
        ],
    ),
    (
        "input",
        &[
            "touch_mode",
            "shortcut_panel",
            "checkbox_absolute_mouse_mode",
            "checkbox_show_onscreen_controls",
            "checkbox_osc_below",
        ],
    ),
    (
        "audio",
        &[
            "list_audio_config",
            "checkbox_spatial_sound",
            "checkbox_host_audio",
            "checkbox_enable_mic",
            "checkbox_sound_as_media",
            "checkbox_mic_button",
        ],
    ),
    (
        "streaming",
        &["checkbox_enable_perf_overlay", "network_tests"],
    ),
    (
        "app",
        &[
            "theme",
            "plugins",
            "list_languages",
            "list_open_on_start",
            "help",
            "report_problem",
            "check_updates_now",
        ],
    ),
    (
        "advanced",
        &[
            "video_format",
            "checkbox_phone_performance_hints",
            "list_decoder_cpu_warmup",
            "gpu_driver",
        ],
    ),
    ("debug", &["list_fec_choice"]),
];

/// Every desktop row on both platforms and the Android preference it is: a setting's first key or
/// an action row's name, then Android's key. A row is main when its match is in `MAIN_KEYS`.
pub(in crate::ui) const ANDROID_KEYS: &[(&str, &str)] = &[
    // Quick settings
    ("simple_smoothness", "simple_smoothness"),
    ("simple_picture", "simple_picture"),
    ("simple_hdr", "simple_hdr"),
    ("simple_screen", "simple_screen"),
    ("simple_back", "simple_back_to_recommended"),
    // Video
    ("width", "list_resolution"),
    ("fps", "list_fps"),
    ("bitrate_kbps", "seekbar_bitrate_kbps"),
    ("mobile_bitrate", "list_mobile_bitrate_kbps"),
    ("codec", "video_format"),
    ("hdr", "checkbox_enable_hdr"),
    ("hdr_format", "list_hdr_format"),
    ("hdr_calibration", "hdr_calibration"),
    ("color_lut", "color_lut"),
    ("prefer_yuv444", "sharp_color"),
    ("sdr_10bit", "checkbox_enable_sdr_10bit"),
    ("frame_warp", "checkbox_frame_warp"),
    ("motion_cover", "checkbox_motion_cover"),
    ("frame_generation", "list_frame_generation"),
    ("rtx_hdr", "list_rtx_hdr"),
    ("rtx_video", "list_rtx_video"),
    ("adaptive_quality", "adaptive_quality_mode"),
    ("quality_min_short_edge", "adaptive_quality_min_resolution"),
    ("quality_min_fps", "adaptive_quality_min_fps"),
    // Display & image
    ("video_scaling", "video_scaling"),
    ("screen_timeout_minutes", "screen_timeout_minutes"),
    ("vrr", "checkbox_vrr"),
    ("frame_pacing", "frame_pacing"),
    ("fractional_vsync", "checkbox_fractional_vsync"),
    ("phase_lock", "checkbox_phase_lock"),
    ("upscaling", "upscaling_mode"),
    ("upscale_sharpness", "upscaling_sharpness"),
    ("align_video_top", "video_alignment"),
    ("virtual_display_scale", "seekbar_virtual_display_scale"),
    ("virtual_display_dpi", "list_virtual_display_dpi"),
    ("host_display", "host_display_location"),
    // Mouse & keyboard
    ("mouse_mode", "checkbox_absolute_mouse_mode"),
    (
        "keyboard_follows_text_fields",
        "checkbox_keyboard_follows_text_fields",
    ),
    ("clipboard_sync", "checkbox_clipboard_sync"),
    // Controller
    ("controllers", "controllers"),
    ("emulated_controller", "list_emulated_controller"),
    ("controller_players", "controller_players"),
    ("controller_buttons", "controller_button_mapping"),
    ("controller_test", "controller_test"),
    ("swap_face_buttons", "checkbox_flip_face_buttons"),
    ("gamepad_quit_combo", "list_gamepad_quit_combo"),
    ("gamepad_menu_combo", "list_gamepad_menu_combo"),
    ("deadzone", "seekbar_deadzone"),
    ("stick_outer_deadzone", "seekbar_stick_outer_deadzone"),
    ("trigger_deadzone", "seekbar_trigger_deadzone"),
    ("controller_motion", "checkbox_gamepad_motion_sensors"),
    ("gyro_button", "list_gyro_button"),
    ("rumble_feel", "list_rumble_feel"),
    ("controller_mouse", "checkbox_mouse_emulation"),
    ("gamepad_radial_wheel", "gamepad_radial_wheel"),
    (
        "gamepad_radial_wheel_button",
        "list_gamepad_radial_wheel_button",
    ),
    ("radial_wheel_slots", "radial_wheel_places"),
    ("analog_scrolling", "analog_scrolling"),
    ("mouse_fixed_step", "checkbox_mouse_emulation_fixed_step"),
    (
        "mouse_emulation_sensitivity",
        "seekbar_mouse_emulation_sensitivity",
    ),
    (
        "gamepad_touchpad_as_mouse",
        "checkbox_gamepad_touchpad_as_mouse",
    ),
    ("control_center_favorites", "control_center_favorites"),
    ("control_center_scale", "list_control_center_scale"),
    ("controller_shortcuts_help", "controller_shortcuts_help"),
    ("controller_combos", "controller_shortcut_combos"),
    ("controller_button_combos", "controller_button_combos"),
    ("guide_hold_ms", "list_guide_menu_hold"),
    ("back_opens_menu", "back_button"),
    ("stream_menu_buttons", "list_stream_menu_button_y"),
    ("keyboard_shortcuts", "keyboard_shortcuts_editor"),
    ("mouse_speed", "seekbar_mouse_speed"),
    ("mouse_nav_buttons", "checkbox_mouse_nav_buttons"),
    ("stream_hotkeys", "stream_hotkeys"),
    ("capture_system_keys", "checkbox_capture_system_keys"),
    ("right_alt_as_meta", "checkbox_right_alt_as_meta"),
    ("work_shortcut_mode", "list_work_shortcut_mode"),
    (
        "pc_keyboard_function_keys",
        "checkbox_pc_keyboard_function_keys",
    ),
    ("pc_keyboard_number_row", "checkbox_pc_keyboard_number_row"),
    (
        "pc_keyboard_navigation_keys",
        "checkbox_pc_keyboard_navigation_keys",
    ),
    ("controller_audio", "checkbox_usb_dualsense_haptics"),
    ("usb_ask", "checkbox_usb_ask"),
    ("usb_auto_forwarding", "checkbox_usb_auto_forwarding"),
    // Audio
    ("audio", "list_audio_config"),
    ("spatial_sound", "checkbox_spatial_sound"),
    ("play_audio_on_host", "checkbox_host_audio"),
    ("microphone", "checkbox_enable_mic"),
    ("mic_echo_cancel", "list_mic_echo_cancel"),
    ("mic_noise_suppression", "checkbox_mic_noise_suppression"),
    ("mic_auto_gain", "checkbox_mic_auto_gain"),
    ("mic_gain", "seekbar_mic_gain"),
    ("mute_on_focus_loss", "checkbox_mute_on_focus_loss"),
    ("audio_passthrough", "list_audio_passthrough_format"),
    // Streaming
    ("overlay", "checkbox_enable_perf_overlay"),
    ("overlay_position", "performance_overlay_position"),
    ("overlay_size", "performance_overlay_size"),
    ("overlay_panel_opacity", "performance_overlay_panel_opacity"),
    ("auto_reconnect", "checkbox_auto_reconnect"),
    ("connection_test", "network_tests"),
    ("client_roaming", "checkbox_client_roaming"),
    ("network_grace_ms", "list_network_grace"),
    ("jumbo_frames", "jumbo_frames"),
    ("wifi_keepawake", "checkbox_wifi_keepawake"),
    ("internet_play", "checkbox_internet_play"),
    ("private_networks", "private_networks"),
    ("wake_on_lan", "checkbox_wake_on_lan"),
    ("hide_connection_warnings", "checkbox_disable_warnings"),
    ("stream_tips", "stream_tips"),
    ("compact_overlay_metrics", "performance_overlay_customize"),
    (
        "compact_overlay_device_info",
        "checkbox_compact_overlay_device_info",
    ),
    ("dual_screen", "checkbox_dual_screen"),
    ("second_screen_width", "list_resolution_screen2"),
    ("input_only_any_host", "checkbox_input_only_any_host"),
    // App
    ("theme", "theme"),
    ("plugins", "plugins"),
    ("language", "list_languages"),
    ("open_on_start", "list_open_on_start"),
    ("quick_resume", "checkbox_quick_resume"),
    ("ui_sounds", "checkbox_ui_sounds"),
    ("pin_lock", "pin_lock"),
    ("backup_and_sync", "backup_and_sync"),
    ("backup_restore", "backup_and_sync"),
    ("help", "help"),
    ("report_problem", "report_problem"),
    ("check_updates_now", "check_updates_now"),
    ("check_updates", "checkbox_check_updates"),
    ("beta_releases", "checkbox_beta_releases"),
    ("home_card_size", "checkbox_small_icon_mode"),
    ("home_artwork", "checkbox_home_artwork"),
    ("games_outside", "checkbox_games_outside"),
    ("show_debug_settings", "checkbox_show_debug_settings"),
    ("about_app", "about_app"),
    ("reset_all", "reset_all"),
    ("ui_zoom", "list_ui_scale"),
    ("high_contrast", "checkbox_high_contrast"),
    ("reduce_motion", "list_reduce_motion"),
    // Debug
    ("error_correction", "list_fec_choice"),
    ("full_range", "checkbox_full_range"),
    ("pyrowave_pace", "pace_calibration"),
    ("latency_benchmark", "latency_benchmark"),
    ("export_latency_csv", "export_latency_csv"),
];

/// Main rows Android has no match for: the desktop's window (and the Mac's Restart now under it
/// after a change to or from Own Space), the Mac's variable-refresh awake-core switch, the
/// graphics card and renderer beside Android's own Advanced main rows, and the two of Nightjar
/// Root, which is there for them.
pub(in crate::ui) const DESKTOP_MAIN: [&str; 9] = [
    "mcp_allow_requests",
    "siri_remote_use",
    "window_mode",
    "restart_nightjar",
    "mac_vrr_awake_core",
    "graphics_card",
    "renderer",
    "webos_root_tune",
    "webos_game_mode",
];

/// The action rows: they open a page or run a test and store nothing, so no setting key names them.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::ui) const ACTION_ROWS: [&str; 34] = [
    "mobile_bitrate",
    "hdr_calibration",
    "color_lut",
    "restart_nightjar",
    "frame_generation_pacing",
    "controller_players",
    "controller_buttons",
    "controller_test",
    "steam_controller_access",
    "controller_shortcuts_help",
    "controller_combos",
    "keyboard_shortcuts",
    "stream_hotkeys",
    "connection_test",
    "private_networks",
    "plugins",
    "pin_lock",
    "backup_and_sync",
    "backup_restore",
    "help",
    "report_problem",
    "check_updates_now",
    "sign_in",
    "about_app",
    "logs",
    "reset_all",
    "pyrowave_pace",
    "latency_benchmark",
    "export_latency_csv",
    "steamgriddb_key",
    "igdb_client_id",
    "igdb_client_secret",
    "simple_screen",
    "simple_back",
];

/// Whether the row `id` (a setting's first key, an action's name) is one of its section's main rows.
pub(in crate::ui) fn main_row(id: &str) -> bool {
    DESKTOP_MAIN.contains(&id)
        || ANDROID_KEYS.iter().any(|&(desktop, android)| {
            desktop == id && MAIN_KEYS.iter().any(|(_, main)| main.contains(&android))
        })
}

/// How a row answers the search, and whether only its preview card's words do.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Answer {
    hit: settings_search::Hit<'static>,
    preview: bool,
}

/// Whether a value for the setting `key` set on the page `screen` is ever read: the main settings
/// have them all, a PC's, game's or profile's own only what can differ there. An action row, whose
/// `key` is no setting, is up to the page.
pub(in crate::ui) fn page_offers(screen: Screen, key: &str) -> bool {
    use crate::config::{DESKTOP_OVERRIDE_KEYS, DESKTOP_SETTING_KEYS};
    let layered = matches!(
        screen,
        Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_)
    );
    if no_effect_here(key, cfg!(target_os = "macos")) {
        return false;
    }
    if nightjar_policy::client_commands::is_key(key) && matches!(screen, Screen::ProfileSettings(_))
    {
        return false;
    }
    let there = match key {
        // The PC is reached and woken before a game of it is chosen, and the background check that
        // reaches it over the internet knows the PC but no profile.
        "internet_play" => matches!(screen, Screen::HostSettings(_)),
        "wake_on_lan" => !matches!(screen, Screen::AppSettings(_)),
        _ => DESKTOP_OVERRIDE_KEYS.contains(&key),
    };
    !layered || there || !DESKTOP_SETTING_KEYS.contains(&key)
}

/// Whether a TV, iPhone or iPad leaves out the row `id`.
pub(super) fn hidden_here(tv: bool, apple_tv: bool, ios: bool, id: &str) -> bool {
    tv && super::tv::hides_for(apple_tv, id) || ios && super::ios::hides(id)
}

/// Whether the setting `key` does nothing on this system, so its row is left out. A Mac always
/// decodes with VideoToolbox when it can, whatever Native decoders says.
fn no_effect_here(key: &str, mac: bool) -> bool {
    mac && key == "native_decoding"
}

/// The keys that make up one layered choice: a client command row edits the whole command layer.
pub(super) fn scope_keys<'a>(keys: &'a [&'static str]) -> &'a [&'static str] {
    if keys
        .first()
        .is_some_and(|key| nightjar_policy::client_commands::is_key(key))
    {
        &nightjar_policy::client_commands::KEYS
    } else {
        keys
    }
}

/// An advisory applies to one row. A parent blocks its entire group until `always`.
#[derive(Clone)]
pub(super) struct Idle {
    pub(super) reason: String,
    pub(super) parent: Option<(&'static str, &'static str)>,
}

/// The settings page's rows as it draws them: the open section's while browsing, every row the
/// search finds while searching, each section's and group's heading over its first row drawn.
pub(in crate::ui) struct Rows<'a> {
    pub(super) layer: Option<(&'a Settings, &'a mut Overrides)>,
    /// The page the rows are on, which leaves out what holds only elsewhere ([`page_offers`]).
    pub(super) screen: Screen,
    /// Whether this page offers the desktop-only client commands.
    pub(super) commands_offered: bool,
    /// Keep and Reset share a focus target for this scope only, even when the row moves.
    pub(super) layer_id: Id,
    /// A PC without display modes shows only its physical/virtual choice.
    pub(super) display_modes: bool,
    /// The profile whose values the main settings show (`profile_values`).
    pub(super) profile: Option<&'a mut ProfileValues>,
    /// Where a row's inherited value comes from when not the main settings (`Launcher::inherited_from`).
    pub(super) sources: &'a [(Overrides, String)],
    /// The scope of a local change: "For this PC", "For this game" or "In this profile".
    pub(super) own: &'static str,
    /// The search; empty while browsing.
    pub(super) query: Query,
    /// A search draws the rows once for each rank, best first: the rank drawn now, how each row
    /// answered (asked in the first pass, in the order they come), and the row that comes next.
    pub(super) pass: u8,
    pub(super) hits: Vec<(&'static str, Option<Answer>)>,
    pub(super) at: usize,
    /// The words people use that found the next row, where its own texts lack them.
    pub(super) also: Option<&'static str>,
    /// The section shown while browsing.
    pub(super) open: &'static str,
    pub(super) section: &'static str,
    pub(super) group: &'static str,
    /// The heading waiting for the first row drawn under it: the section's while listing them all
    /// (true), a group's title (empty: a gap only).
    pub(super) heading: Option<(bool, &'static str)>,
    /// Each Reset or Keep button drawn, with the control of its row.
    pub(super) actions: Vec<(Id, Id)>,
    /// On the page of the essential settings, the rows of this pass over the sections.
    pub(super) only: &'static [&'static str],
    /// The Controller section draws its rows twice: those of the part chosen on the picture (true)
    /// right below it, then all the others.
    pub(super) part: Option<(&'static [&'static str], bool)>,
    /// The next row's control is this line of stops, as wide as the row.
    pub(super) line: Option<super::pacing_stops::Line>,
    /// The row drawn last, for the arrow keys' way to it and from it (`walk`).
    pub(super) above: Option<RowSpot>,
    /// Rows drawn, per section.
    pub(super) found: [usize; SECTION_COUNT],
    /// On a TV, whose rows for the desktop alone are left out (`super::tv`).
    pub(super) tv: bool,
    /// On an Apple TV (`Launcher::apple_tv`), which alone has the Siri Remote's row.
    pub(super) apple_tv: bool,
    /// On iOS / iPadOS, hiding desktop-only rows and showing mobile rows (`super::ios`).
    pub(super) ios: bool,
    /// A Windows or Linux computer with a touch screen, which has the finger taps' rows
    /// (`super::finger_tap_rows`).
    pub(super) touch_screen: bool,
    /// Whether the rows that follow are drawn: a setting they depend on or this device can rule
    /// them out (`when`).
    pub(super) shown: bool,
    /// Each section's fold is open.
    pub(super) more: [bool; SECTION_COUNT],
    /// The section's main rows its gates show so far, and the rows behind its fold.
    pub(super) mains: usize,
    pub(super) folded: usize,
    /// The open section's fold row, waiting for its count at the section's end.
    pub(super) fold: Option<FoldRow>,
    /// The open section has rows behind its fold: the fold row comes at the section's end, the
    /// last line of its card, under the rows it opens.
    pub(super) fold_at: Option<usize>,
    /// The section whose fold row was clicked.
    pub(super) toggled: Option<usize>,
    /// The first row drawn takes focus (a new page).
    pub(super) focus_first: bool,
    /// The keys whose row was drawn: a second row of the same setting (Custom resolution,
    /// Bitrate) gets no Reset of its own.
    pub(super) reset_drawn: Vec<&'static str>,
    pub(super) defaults: &'static Settings,
    pub(super) display: Display,
    pub(super) style: crate::glyphs::Style,
    /// The id of each row drawn, in order, with whether it sits behind its section's fold.
    pub(super) drawn: Vec<(&'static str, bool)>,
    /// The next row's action name (an action row has no key), its note, and room its control
    /// takes beyond the usual.
    pub(super) action: Option<&'static str>,
    pub(super) note: Option<(String, Color32)>,
    pub(super) room: f32,
    /// Why the next row does nothing now (`applies`): it is left out while it holds its default,
    /// and search finds it with this reason. `held` says an action row holds a value of its own.
    pub(super) idle: Option<Idle>,
    pub(super) held: bool,
    /// When set for the next row, a click on Reset sets `reset_clicked` instead of resetting only
    /// the row's own keys (used by Recommended's `simple_*` rows and individual stream buttons).
    pub(super) defer_reset: bool,
    pub(super) reset_clicked: bool,
    /// The main settings' value under the profile's, for a row of its own Reset (`defer_reset`).
    pub(super) under: Option<Under>,
    /// The row drawn last says that it is the profile's (`settle`).
    pub(super) of_profile: bool,
    /// Per-row default label and changed flag for rows that share one underlying map/setting key.
    pub(super) custom_reset: Option<(&'static str, bool)>,
    /// The next row's preview card, shown on deliberate interaction; search indexes its words too.
    pub(super) preview: Option<Preview>,
    /// Optional picture/caption override for a preview card (e.g. Recommended VRR/HDR rows).
    pub(super) preview_override: Option<(Picture, &'static str)>,
    /// True when the active search matched the next row specifically through its preview words.
    pub(super) preview_matched: bool,
    /// Previewable row ids whose visual details diagram is currently expanded.
    pub(super) open_previews: &'a mut Vec<&'static str>,
    /// While "Customized only" is on, the rows it has listed so far
    /// ([`SettingsView::customized_kept`]).
    pub(super) customized: Option<&'a mut Vec<&'static str>>,
}

/// The main settings' value under a profile's.
pub(super) struct Under {
    pub(super) value: String,
    /// Reset takes the setting out of the profile, so it shows for an equal value too.
    pub(super) release: bool,
}

/// The fold row of the open section, drawn before its first folded row; its words come once the
/// section's folded rows are counted.
pub(super) struct FoldRow {
    painter: egui::Painter,
    words: egui::layers::ShapeIdx,
    rect: Rect,
    response: Response,
    open: bool,
}

/// Where a drawn row's targets are, for the arrow keys.
#[derive(Clone, Copy)]
pub(super) struct RowSpot {
    pub(super) control: Id,
    /// The control's place; of a line, all its stops'.
    pub(super) rect: Rect,
    /// Where Down comes onto the row and where Up does: its control, or the ends of an upright line.
    pub(super) ends: [Id; 2],
    /// The row's "Show details".
    pub(super) details: Option<Id>,
    pub(super) line: bool,
    /// The control is the link to the row that turns this one on.
    pub(super) link: bool,
}

/// Where `focused` stands on the page `ui` draws, not in a list over it.
pub(super) fn focus_rect(ui: &Ui, focused: Id) -> Option<Rect> {
    // As in `row::focus_in_row`: `read_response` could take the focus.
    ui.ctx().viewport(|v| {
        let widgets = [&v.this_pass.widgets, &v.prev_pass.widgets];
        let found = widgets.into_iter().find_map(|w| w.get(focused));
        found
            .filter(|r| r.layer_id == ui.layer_id())
            .map(|r| r.rect)
    })
}

impl Rows<'_> {
    /// The list as it stands: another one opens with all its rows at once ([`arrival`]).
    pub(super) fn page(&self) -> Id {
        Id::unique((
            "settings page",
            self.screen,
            self.open,
            self.more,
            self.searching(),
            self.customized_only(),
        ))
    }

    pub(super) fn searching(&self) -> bool {
        !self.query.is_empty()
    }

    pub(super) fn customized_only(&self) -> bool {
        self.customized.is_some()
    }

    /// Whether the rows come from every section (a search or "Customized only"), not the open one.
    pub(super) fn listing(&self) -> bool {
        self.searching() || self.customized_only()
    }

    /// Whether "Customized only", while it is on, leaves the row `id` out. A row it listed once stays.
    pub(super) fn left_out(&mut self, id: &'static str, customized: bool) -> bool {
        let Some(kept) = self.customized.as_deref_mut() else {
            return false;
        };
        if kept.contains(&id) {
            return false;
        }
        if customized {
            kept.push(id);
        }
        !customized
    }

    /// Whether this is the page of the essential settings.
    pub(super) fn essentials(&self) -> bool {
        self.open == QUICK_SETTINGS && !self.listing()
    }

    /// Up and Down between `row`, just drawn, and the one above it. egui looks for the nearest target
    /// straight ahead, and from a line of stops, a "Show details" or a link on the left the next row's
    /// control on the right is none: it would pass that row by. Within an upright line egui's way from
    /// stop to stop is the right one.
    pub(super) fn walk(&mut self, ui: &Ui, row: RowSpot) {
        let above = self.above.replace(row);
        let ctx = ui.ctx();
        let pressed = |key| ctx.input(|i| i.modifiers.is_none() && i.key_pressed(key));
        let (key, down) = if pressed(Key::ArrowDown) {
            (Key::ArrowDown, true)
        } else if pressed(Key::ArrowUp) {
            (Key::ArrowUp, false)
        } else {
            return;
        };
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return;
        };
        // On the stop of `line` that nothing of it lies beyond: any where they stand side by side.
        let leaves = |line: RowSpot| {
            line.line
                && focus_rect(ui, focused).is_some_and(|at| {
                    line.rect.contains(at.center())
                        && if down {
                            at.bottom() > line.rect.bottom() - 1.0
                        } else {
                            at.top() < line.rect.top() + 1.0
                        }
                })
        };
        let within = if down {
            row.details.filter(|_| leaves(row))
        } else {
            (row.line && row.details == Some(focused)).then_some(row.ends[1])
        };
        let to = within.or_else(|| {
            let above = above?;
            let link = row.link || above.link;
            if down {
                let from_details = above.details == Some(focused);
                let past = above.details.is_none() && leaves(above);
                let onto = (row.line || link) && focused == above.control && !above.line;
                (from_details || past || onto).then_some(row.ends[0])
            } else {
                let onto = (above.line || link) && focused == row.control && !row.line;
                let past = above.details.is_none() && leaves(row);
                (onto || past).then_some(above.ends[1])
            }
        });
        if let Some(to) = to {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            // egui's own move is cancelled.
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(to);
            });
            ctx.request_repaint();
        }
    }

    /// Whether this pass over the sections leaves the row `id` to another one.
    pub(super) fn elsewhere(&self, id: &str) -> bool {
        self.essentials() && !self.only.contains(&id)
            || self
                .part
                .is_some_and(|(keys, chosen)| keys.contains(&id) != chosen)
    }

    /// Whether these are the rows of the part chosen on the controller's picture. All of them show, as
    /// the part is their heading: none waits behind the fold, and the groups they come from say
    /// nothing here.
    pub(super) fn of_part(&self) -> bool {
        self.part.is_some_and(|(_, chosen)| chosen)
    }

    /// Starts `title`'s rows.
    pub(super) fn section(&mut self, ui: &mut Ui, title: &'static str) {
        self.finish(ui);
        (self.section, self.group) = (title, "");
        self.heading = self.listing().then_some((true, title));
        (self.mains, self.folded) = (0, 0);
        self.always();
    }

    /// Starts a group of rows inside the section, such as Refresh rate; an empty title parts the
    /// rows that follow from the group before without a heading.
    pub(super) fn group(&mut self, title: &'static str) {
        self.group = title;
        let section = match self.heading {
            Some((true, section)) => Some(section),
            _ => None,
        };
        self.heading = match section {
            // Listing every section, with no row of this one drawn yet: the section's heading still comes first.
            Some(section) => Some((true, section)),
            None => Some((false, title)),
        };
        self.always();
    }

    /// The rows that follow are drawn only while `shown`. Every call narrows; `always` lifts it.
    pub(super) fn when(&mut self, shown: bool) {
        self.shown &= shown;
    }

    pub(super) fn always(&mut self) {
        self.shown = true;
        self.idle = None;
    }

    /// Like `when`, but search and saved values still show the children, with a link to the
    /// first unmet parent. Device and scope exclusions still go through `accepts`.
    pub(super) fn requires(
        &mut self,
        active: bool,
        key: &'static str,
        label: &'static str,
        reason: impl FnOnce() -> String,
    ) {
        if !active && self.idle.is_none() {
            self.idle = Some(Idle {
                parent: Some((key, label)),
                reason: reason(),
            });
        }
    }

    /// Only the one-row advisory is consumed. A parent can have several children.
    pub(super) fn row_reason(&mut self) -> Option<Idle> {
        if self.idle.as_ref()?.parent.is_some() {
            self.idle.clone()
        } else {
            self.idle.take()
        }
    }

    /// The next row is the action `id`.
    pub(super) fn action(&mut self, id: &'static str) {
        self.action = Some(id);
    }

    /// A line the next row always shows under its label, such as a warning about its value.
    pub(super) fn note(&mut self, text: String, color: Color32) {
        self.note = Some((text, color));
    }

    /// The next row's Reset button reports a click through [`take_reset`] instead of directly
    /// overwriting only its keys.
    pub(super) fn defer_reset(&mut self) {
        self.defer_reset = true;
        self.reset_clicked = false;
    }

    pub(super) fn take_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset_clicked)
    }

    /// Saves what the row drawn last changed where that row says: in the profile or the main settings.
    pub(super) fn settle(&mut self, s: &mut Settings) {
        let of_profile = std::mem::take(&mut self.of_profile);
        if let Some(profile) = self.profile.as_deref_mut() {
            profile.settle(of_profile, s);
        }
    }

    /// Whether the Quick settings row `id` is the profile's.
    pub(super) fn quick_of_profile(&self, id: &str) -> bool {
        self.profile.as_ref().is_some_and(|p| p.sets_quick(id))
    }

    /// Reset on the Quick settings row `id`: where it is the profile's, the main settings' values show
    /// again. False where it is not.
    pub(super) fn release(&mut self, id: &str, s: &mut Settings) -> bool {
        let own = self.quick_of_profile(id);
        if let Some(profile) = self.profile.as_deref_mut().filter(|_| own) {
            profile.release(id, s);
        }
        own
    }

    /// The next row's Reset lets go of what the profile sets there, for the main settings' `value`.
    pub(super) fn releases(&mut self, value: String) {
        self.under = Some(Under {
            value,
            release: true,
        });
    }

    /// Overrides the Reset button's default tooltip text and differs flag on the next row.
    pub(super) fn custom_reset(&mut self, default: &'static str, differs: bool) {
        self.custom_reset = Some((default, differs));
    }

    /// Room the next row's control takes beyond the usual column (a PC's list beside its button).
    pub(super) fn room(&mut self, width: f32) {
        self.room = width;
    }

    /// The next row offers `card`: a contextual picture of the value chosen, shown on interaction.
    pub(super) fn preview(&mut self, card: Preview) {
        self.preview = Some(card);
        self.preview_override = None;
    }

    /// Like [`preview`], with a custom picture and caption (used by Recommended's summary rows).
    pub(super) fn preview_with(&mut self, card: Preview, picture: Picture, caption: &'static str) {
        self.preview = Some(card);
        self.preview_override = Some((picture, caption));
    }

    /// Marks `id`'s contextual preview diagram open for this visit.
    pub(super) fn reveal_preview(&mut self, id: &'static str) {
        if !self.open_previews.contains(&id) {
            self.open_previews.push(id);
        }
    }

    /// The next row can do something only while `applies` (its mode, the setting it belongs to, or
    /// what this device has): otherwise it is left out while it holds its default, and search
    /// finds it saying `reason`. A row holding another value stays, with the reason as its note.
    /// The main settings alone decide, as on Android: for a PC, game or profile whose own choice
    /// makes the row act, search opens it.
    pub(super) fn applies(&mut self, applies: bool, reason: impl FnOnce() -> String) {
        if self.idle.as_ref().is_none_or(|idle| idle.parent.is_none()) {
            self.idle = (!applies).then(|| Idle {
                parent: None,
                reason: reason(),
            });
        }
    }

    /// The next row is never left out, since a running stream can make it act without its page
    /// (the Control Center's Stream size, the mouse mode shortcut, V-Sync taking over from VRR), or a
    /// PC's own page that doesn't have the row; but while the settings leave it nothing to do it says `reason`.
    pub(super) fn unused(&mut self, applies: bool, reason: impl FnOnce() -> String) {
        if !applies && self.note.is_none() {
            self.note = Some((reason(), *ON_SURFACE_VARIANT));
        }
    }

    /// Whether row `id` can possibly be shown or counted in this pass. Closed sections while
    /// browsing and gated-out rows skip value formatting and `ctx.data` checks.
    pub(super) fn accepts(&self, id: &'static str) -> bool {
        self.shown
            && page_offers(self.screen, id)
            && !(nightjar_policy::client_commands::is_key(id) && !self.commands_offered)
            // A section the TV leaves out of its list has no rows for the search to find either.
            && !(self.tv && super::tv::hides_section(self.apple_tv, self.section))
            && !hidden_here(self.tv, self.apple_tv, self.ios, id)
            && !(id == "hdr_calibration"
                && !(crate::platform_hooks::hooks().hdr_calibration_supported)())
            && (self.apple_tv || !super::tv::is_apple_tv_only(id))
            && (super::tv::is_rooted_app() || !super::tv::is_rooted_only(id))
            && (self.ios
                || !super::ios::is_ios_only(id)
                || super::tv::shares_with_ios(self.apple_tv, id)
                || super::finger_tap_rows::here(id, self.touch_screen))
            && !self.elsewhere(id)
            && (self.essentials() || self.listing() || self.section == self.open)
    }

    /// Whether the row `id` is drawn; draws the fold and the headings waiting for it. An `idle`
    /// row (`applies`) shows only in search. A `pinned` row (customized away from default or set
    /// in the active override layer) stays visible outside a closed "More … settings" fold so
    /// customized settings are never hidden (`nightjar#422`).
    pub(super) fn shows(
        &mut self,
        ui: &mut Ui,
        id: &'static str,
        label: &str,
        description: &str,
        idle: bool,
        pinned: bool,
    ) -> bool {
        if !self.accepts(id) || (idle && !self.searching()) {
            return false;
        }
        let at = section_index(self.section);
        // An Apple TV lists every row: a fold is one more stop for the remote (as its section list
        // has none). Customized rows stay outside the fold so they remain easy to see and reset,
        // without masquerading as structural main rows (otherwise a section with no main rows
        // could hide later default rows after a customized row with no fold button to open them).
        let structural_main = main_row(id) || (self.open == QUICK_SETTINGS && !self.listing());
        let folded = !structural_main && !cfg!(target_os = "tvos") && !pinned && !self.of_part();
        // A section without structural main rows here (Advanced on most computers) lists its rows
        // straight away, as does one whose first rows come before a main one (a touch screen's in
        // Mouse & keyboard): those are not behind its fold.
        let behind = folded && self.mains > 0;
        if structural_main {
            self.mains += 1
        } else if behind {
            self.folded += 1
        }
        let browsing =
            !self.listing() && (self.section == self.open || self.open == QUICK_SETTINGS);
        if behind && browsing {
            // The rows it opens follow the main rows in the same card; the fold row ends it.
            self.fold_at = Some(at);
        }
        self.preview_matched = false;
        let visible = if self.searching() {
            let answer = self
                .answer(id, label, description)
                .filter(|answer| answer.hit.rank == self.pass);
            self.preview_matched = answer.is_some_and(|answer| answer.preview);
            self.also = answer.and_then(|answer| answer.hit.also);
            answer.is_some()
        } else {
            self.customized_only() || (browsing && !(behind && !self.more[at]))
        };
        if !visible {
            return false;
        }
        let heading = self.heading.take().filter(|_| !self.of_part());
        if self.essentials() {
            // The groups of the sections these rows come from say nothing here.
            let of = |id: &str| essentials::group(id);
            let before = self.drawn.last().and_then(|(id, _)| of(id));
            if let Some(group) = of(id).filter(|group| before != Some(*group)) {
                let above = if before.is_some() {
                    crate::theme::plugin_metrics::gap(space::XL)
                } else {
                    0.0
                };
                group_heading(ui, group, above);
            }
        } else if let Some((section, title)) = heading {
            if section {
                search_heading(ui, title);
                // The group this row is in, right under the section, as close as a row would be.
                if !self.group.is_empty() {
                    group_heading(ui, self.group, 0.0);
                }
            } else if title.is_empty() {
                ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
            } else {
                group_heading(ui, title, crate::theme::plugin_metrics::gap(space::XL));
            }
        }
        self.found[at] += 1;
        self.drawn.push((id, behind));
        true
    }

    /// Starts drawing the rows of `rank`: false when the search found none.
    pub(super) fn start_pass(&mut self, rank: u8) -> bool {
        (self.pass, self.at) = (rank, 0);
        rank == 0
            || self
                .hits
                .iter()
                .any(|(_, answer)| answer.is_some_and(|answer| answer.hit.rank == rank))
    }

    /// How the row `id` answers the search. Later passes ask for the same rows in the same order;
    /// where a control changed what is listed in between, the row is looked at again.
    fn answer(&mut self, id: &'static str, label: &str, description: &str) -> Option<Answer> {
        let at = self.at;
        self.at += 1;
        if let Some((_, answer)) = self.hits.get(at).filter(|(seen, _)| *seen == id) {
            return *answer;
        }
        let mut texts = vec![tr(description), tr(self.section)];
        if id == "bitrate_kbps" {
            texts.push(tr("Automatic bitrate"));
            if !(self.tv && super::tv::hides("lower_bitrate")) {
                texts.push(tr("Adaptive bitrate"));
            }
        }
        if !self.group.is_empty() {
            texts.push(tr(self.group));
        }
        let android = ANDROID_KEYS.iter().find(|(desktop, _)| *desktop == id);
        let words = settings_search::desktop_words(id, android.map(|(_, key)| *key));
        let rank = |texts: &[&str]| settings_search::rank(&self.query, tr(label), texts, words);
        let answer = match (rank(&texts), self.preview) {
            (Some(hit), _) => Some(Answer {
                hit,
                preview: false,
            }),
            (None, Some(preview)) => {
                texts.extend(preview.search_words());
                rank(&texts).map(|hit| Answer { hit, preview: true })
            }
            (None, None) => None,
        };
        if self.pass == 0 {
            self.hits.push((id, answer));
        }
        answer
    }

    /// The fold over the section's other rows, the last line of the section: "More … settings
    /// (n)", or "Fewer … settings" under the rows while open. Its words wait for the count (`finish`).
    pub(super) fn fold_row(&mut self, ui: &mut Ui, at: usize) {
        let open = self.more[at];
        let rect = group_row(ui, |ui| {
            ui.allocate_space(vec2(
                ui.available_width(),
                design_tokens::SIZE_ROW_HEIGHT - 8.0,
            ));
        });
        let spot = rect.shrink(4.0);
        let response = ui
            .interact(
                spot,
                Id::unique("settings-fold").with(self.section),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let painter = ui.painter().clone();
        let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
        let mut lift = Vec::new();
        paint_lift(
            &mut lift,
            ui.ctx(),
            spot,
            f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
            feel.lift,
        );
        painter.extend(lift);
        let words = painter.add(egui::Shape::Noop);
        // A chevron that points where the rows go: down to open, up to close.
        icons::paint(
            &painter,
            if open { Icon::Up } else { Icon::Down },
            Rect::from_center_size(
                Pos2::new(rect.right() - 28.0, rect.center().y),
                Vec2::splat(20.0),
            ),
            *ON_SURFACE_VARIANT,
        );
        focus_ring(
            ui,
            spot,
            &response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        if response.clicked() {
            self.toggled = Some(at);
        }
        self.fold = Some(FoldRow {
            painter,
            words,
            rect,
            response,
            open,
        });
    }

    /// Ends the section: its fold row, last, says how many rows it holds.
    pub(super) fn finish(&mut self, ui: &mut Ui) {
        if let Some(at) = self.fold_at.take() {
            self.fold_row(ui, at);
        }
        // The rows of several sections share a surface there.
        if !self.essentials() {
            flush_group_run(ui.ctx());
        }
        let Some(fold) = self.fold.take() else { return };
        let name = tr(self.section);
        let words = if fold.open {
            trf("Fewer {} settings", &[&name])
        } else {
            trf("More {} settings ({})", &[&name, &self.folded])
        };
        // Up to the chevron; long words go on in a second line.
        let room =
            fold.rect.width() - 18.0 - 28.0 - 10.0 - crate::theme::plugin_metrics::gap(space::S);
        let galley = fold
            .painter
            .layout(words.clone(), semibold(text::BODY), *ON_SURFACE, room);
        let at = Pos2::new(
            fold.rect.left() + 18.0,
            fold.rect.center().y - galley.size().y / 2.0,
        );
        fold.painter
            .set(fold.words, egui::Shape::galley(at, galley, *ON_SURFACE));
        fold.response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &words));
        fold.painter
            .ctx()
            .accesskit_node_builder(fold.response.id, |node| node.set_expanded(fold.open));
    }
}

/// A section's heading among search results.
pub(super) fn search_heading(ui: &mut Ui, title: &str) {
    ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
    ui.label(
        RichText::new(tr(title))
            .font(bold(text::SECTION))
            .color(ON_SURFACE),
    );
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
}

/// A group's heading inside a section, `above` apart from what comes before it.
pub(super) fn group_heading(ui: &mut Ui, title: &str, above: f32) {
    ui.add_space(above);
    ui.label(
        RichText::new(tr(title))
            .font(bold(text::SECTION))
            .color(ON_SURFACE),
    );
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
}

pub(super) fn stream_menu_button_name(choice: Option<&str>) -> String {
    match choice.map(nightjar_policy::stream_menu::saved_choice) {
        None => tr("Default").to_owned(),
        Some(NO_TILE) => tr("Off").to_owned(),
        Some(id) => crate::stream_menu::ASSIGNABLE
            .iter()
            .find(|(tile, _)| *tile == id)
            .map_or(id, |(_, name)| tr(name))
            .to_owned(),
    }
}

/// A button's saved choice as the list shows it: close_game, saved before Quit game was one
/// choice, is Quit game, so the list highlights it.
#[cfg(test)]
pub(super) fn stream_menu_button_choice(s: &Settings, key: Hotkey) -> Option<String> {
    s.stream_menu_buttons
        .get(&key)
        .map(|saved| nightjar_policy::stream_menu::saved_choice(saved).to_owned())
}

/// The list of what a controller button can run in the stream menu: its own tile, nothing, or any of ours.
pub(super) fn stream_menu_button(ui: &mut Ui, s: &mut Settings, key: Hotkey) -> Response {
    use std::borrow::Cow;
    let before = s
        .stream_menu_buttons
        .get(&key)
        .map(|saved| Cow::Borrowed(nightjar_policy::stream_menu::saved_choice(saved)));
    let mut choice = before.clone();
    let response = Combo::from_id_salt(("stream-menu-button", key.cap()))
        .selected_text(stream_menu_button_name(choice.as_deref()))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, None, tr("Default"));
            ui.selectable_value(&mut choice, Some(Cow::Borrowed(NO_TILE)), tr("Off"));
            for (tile, label) in crate::stream_menu::ASSIGNABLE {
                ui.selectable_value(&mut choice, Some(Cow::Borrowed(tile)), tr(label));
            }
        })
        .response;
    if choice != before {
        match choice {
            Some(id) => {
                s.stream_menu_buttons.insert(key, id.into_owned());
            }
            None => {
                s.stream_menu_buttons.remove(&key);
            }
        }
    }
    response
}

/// The PCs a test can run on from `screen`: a PC's own page its PC, the main settings every paired
/// PC, each only where `can` says the test works.
pub(in crate::ui) fn test_pcs(
    screen: Screen,
    hosts: &Hosts,
    can: impl Fn(&Host) -> bool,
) -> Vec<&Host> {
    match screen {
        Screen::HostSettings(id) => hosts
            .get(id)
            .filter(|h| h.paired() && can(h))
            .into_iter()
            .collect(),
        Screen::Settings => hosts.list.iter().filter(|h| h.paired() && can(h)).collect(),
        _ => Vec::new(),
    }
}

/// The PC of `pcs` a test runs on: the one chosen while it is still there, else the first that is
/// online, else the first.
pub(in crate::ui) fn network_test_pc<'h>(
    pcs: &[&'h Host],
    chosen: Option<u64>,
) -> Option<&'h Host> {
    chosen
        .and_then(|id| pcs.iter().find(|h| h.id == id))
        .or_else(|| pcs.iter().find(|h| h.reach == Reach::Online))
        .or_else(|| pcs.first())
        .copied()
}

/// The list beside a test's button that chooses its PC among several; the choice holds for both
/// tests until Nightjar closes.
pub(super) fn test_pc_choice(
    ui: &mut Ui,
    salt: &str,
    pcs: &[&Host],
    pc: &Host,
    chosen: &mut Option<u64>,
) {
    let mut pick = pc.id;
    let response = Combo::from_id_salt(salt)
        .width(TEST_PC_W - crate::theme::plugin_metrics::gap(space::S))
        .selected_text(pc.display_name())
        .show_ui(ui, |ui| {
            for each in pcs {
                ui.selectable_value(&mut pick, each.id, each.display_name());
            }
        })
        .response;
    name_for_readers(
        ui,
        &response,
        en("PC"),
        en("The paired PC these tests use."),
    );
    if pick != pc.id {
        *chosen = Some(pick);
    }
}

/// What a test's row shows for a PC that is not on the network: its state, no action.
pub(super) fn offline(ui: &mut Ui) -> Response {
    ui.label(
        RichText::new(tr("Offline"))
            .font(regular(text::BODY))
            .color(ON_SURFACE_VARIANT),
    )
}

pub(in crate::ui) fn gyro_button_name(
    button: nightjar_policy::controller::gyro_button::GyroButton,
) -> &'static str {
    use nightjar_policy::controller::gyro_button::GyroButton;
    match button {
        GyroButton::Always => tr("Always"),
        GyroButton::HoldL2 => tr("Hold L2 (LT)"),
        GyroButton::HoldR2 => tr("Hold R2 (RT)"),
        GyroButton::HoldL1 => tr("Hold L1 (LB)"),
        GyroButton::HoldR1 => tr("Hold R1 (RB)"),
        GyroButton::HoldL3 => tr("Hold L3"),
        GyroButton::HoldR3 => tr("Hold R3"),
        GyroButton::SwitchL3 => tr("L3 turns it on and off"),
        GyroButton::SwitchR3 => tr("R3 turns it on and off"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_leaves_out_the_decoder_choice_it_does_not_follow() {
        assert!(no_effect_here("native_decoding", true));
        assert!(!no_effect_here("native_decoding", false));
        assert!(!no_effect_here("hardware_decoding", true));
        assert_eq!(
            page_offers(Screen::Settings, "native_decoding"),
            !cfg!(target_os = "macos")
        );
    }

    #[test]
    fn client_commands_are_offered_on_pc_and_game_pages_but_never_in_profiles() {
        for key in nightjar_policy::client_commands::KEYS {
            assert!(page_offers(Screen::Settings, key), "{key}");
            assert!(page_offers(Screen::HostSettings(1), key), "{key}");
            assert!(page_offers(Screen::AppSettings(1), key), "{key}");
            assert!(!page_offers(Screen::ProfileSettings(1), key), "{key}");
        }
        assert_eq!(
            scope_keys(&["client_command_start"]),
            &nightjar_policy::client_commands::KEYS
        );
        assert_eq!(scope_keys(&["fps"]), &["fps"]);
    }

    /// Regression test (`nightjar#422`): in a section with zero structural main rows (such as
    /// Advanced on macOS or single-GPU Windows), a customized middle row (`pinned = true`) must
    /// never increment `mains` and hide subsequent default rows without a fold button.
    #[test]
    fn pinned_rows_in_mainless_section_never_hide_later_defaults() {
        let ctx = egui::Context::default();
        let defaults: &'static Settings = Box::leak(Box::new(Settings::default()));
        let mut open_previews = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut rows = Rows {
                open: "Expert",
                query: Query::default(),
                pass: 0,
                hits: Vec::new(),
                at: 0,
                also: None,
                found: [0; SECTION_COUNT],
                layer: None,
                screen: Screen::Settings,
                commands_offered: true,
                layer_id: Id::unique("test"),
                display_modes: true,
                profile: None,
                sources: &[],
                own: "",
                tv: false,
                apple_tv: false,
                ios: false,
                touch_screen: false,
                section: "Expert",
                group: "",
                heading: None,
                only: &[],
                part: None,
                line: None,
                above: None,
                actions: Vec::new(),
                shown: true,
                more: [false; SECTION_COUNT],
                mains: 0,
                folded: 0,
                fold: None,
                fold_at: None,
                toggled: None,
                focus_first: false,
                reset_drawn: Vec::new(),
                defaults,
                display: Display {
                    width: 1920,
                    height: 1080,
                    refresh_hz: 60.0,
                    refresh_reported: true,
                },
                style: crate::glyphs::Style::Xbox,
                drawn: Vec::new(),
                action: None,
                note: None,
                room: 0.0,
                idle: None,
                held: false,
                defer_reset: false,
                reset_clicked: false,
                custom_reset: None,
                under: None,
                of_profile: false,
                preview: None,
                preview_override: None,
                preview_matched: false,
                open_previews: &mut open_previews,
                customized: None,
            };
            // Three non-main rows: default, then customized (pinned), then default.
            assert!(!main_row("first_non_main"));
            assert!(!main_row("pinned_non_main"));
            assert!(!main_row("last_non_main"));

            assert!(rows.shows(ui, "first_non_main", "First choice", "", false, false,));
            assert!(rows.shows(ui, "pinned_non_main", "Pinned choice", "", false, true,));
            assert_eq!(
                rows.mains, 0,
                "pinned row must not masquerade as a main row"
            );
            assert!(
                rows.shows(ui, "last_non_main", "Last choice", "", false, false,),
                "later default row must stay visible when no structural main rows exist"
            );
            assert!(rows.fold_at.is_none(), "no fold button should be created");
        });
        out.textures_delta.clear();
    }

    /// A row another setting brings fades in where it stands; the rows of a page that opens are there at once.
    #[test]
    fn a_row_that_arrives_fades_in_and_a_page_does_not() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.1);
        let frame = |time: f64, ids: &[&'static str]| {
            let mut seen = Vec::new();
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                seen.clear();
                for id in ids {
                    seen.push(arrival(ui.ctx(), Id::unique("page"), id));
                }
            });
            out.textures_delta.clear();
            seen
        };
        assert_eq!(frame(1.0, &["a", "c"]), [1.0, 1.0], "a page opens whole");
        let first = frame(1.02, &["a", "b", "c"]);
        assert_eq!((first[0], first[2]), (1.0, 1.0));
        assert!(first[1] > 0.0 && first[1] < 0.5, "{first:?}");
        let next = frame(1.1, &["a", "b", "c"]);
        assert!(next[1] > first[1] && next[1] < 1.0, "{next:?}");
        assert_eq!(frame(1.3, &["a", "b", "c"]), [1.0; 3]);
    }
}
