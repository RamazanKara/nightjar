//! Settings rows for Quick settings, Video, Expert and Display & image.

use super::*;
use nightjar_policy::video_codec::hdr::HdrFormatChoice;

/// Stream smoothness along its line: Auto beside it, then from the least delay to the smoothest.
const SMOOTHNESS: [simple::Smoothness; 4] = [
    simple::Smoothness::Auto,
    simple::Smoothness::LowestDelay,
    simple::Smoothness::Balanced,
    simple::Smoothness::Smoothest,
];

/// What the Screen row says: the size and rate the next stream asks for, read as a stream start reads
/// them (`stream_mode`), a profile's in `settings` already. Custom where they are not this display's own
/// (NJ#522).
fn next_stream(settings: &Settings, display: Display) -> String {
    let (w, h, fps, _) = stream_mode(settings, display);
    let own = Settings {
        width: 0,
        height: 0,
        native_scale: 100,
        fps: 0,
        ..settings.clone()
    };
    let (own_w, own_h, own_fps, _) = stream_mode(&own, display);
    if (w, h, fps) == (own_w, own_h, own_fps) {
        return trf("{0} × {1} at {2} Hz", &[&w, &h, &fps]);
    }
    format!(
        "{} \u{b7} {}",
        tr("Custom"),
        trf("{} × {} at {} fps", &[&w, &h, &fps])
    )
}

/// Which smoothness was picked last, as two of them can be the same settings (Auto and Balanced on a
/// Windows PC without variable refresh rate).
fn smoothness_picked() -> Id {
    Id::unique("smoothness picked last")
}

/// The settings with the choice of the Quick settings row `row` as the profile in use makes it, None where
/// the row is not the profile's. A profile holds what a choice writes, not the choice's name, so the row
/// says the one its values are. Its Reset goes back to what the main settings say.
fn quick_of_profile(
    ui: &Ui,
    rows: &mut Rows<'_>,
    s: &Settings,
    row: SimpleRow,
    display: &Display,
    caps: &simple::Capabilities,
    vrr: bool,
) -> Option<Settings> {
    let id = match row {
        SimpleRow::Smoothness => "simple_smoothness",
        SimpleRow::Picture => "simple_picture",
        SimpleRow::Hdr => "simple_hdr",
    };
    if !rows.quick_of_profile(id) {
        return None;
    }
    let main = &rows.profile.as_ref()?.main;
    let of_main = simple_state(main, display, caps, vrr).0;
    let under = if simple_row_custom(main, display, caps, vrr, row) {
        en("Custom")
    } else {
        match row {
            SimpleRow::Smoothness => simple_smoothness_name(of_main.smoothness),
            SimpleRow::Picture => simple_picture_name(of_main.picture),
            SimpleRow::Hdr => simple_hdr_name(of_main.hdr),
        }
    };
    rows.releases(tr(under).to_owned());
    let mut seen = s.clone();
    let is = |seen: &Settings| !simple_row_custom(seen, display, caps, vrr, row);
    match row {
        SimpleRow::Smoothness => {
            let picked = ui.data(|d| d.get_temp(smoothness_picked()));
            let named = picked.into_iter().chain([s.simple_smoothness]);
            for value in named.chain(simple::Smoothness::ALL) {
                seen.simple_smoothness = value;
                if is(&seen) {
                    return Some(seen);
                }
            }
            seen.simple_smoothness = s.simple_smoothness;
        }
        SimpleRow::Picture => {
            for value in [s.simple_picture].into_iter().chain(simple::Picture::ALL) {
                seen.simple_picture = value;
                if is(&seen) {
                    return Some(seen);
                }
            }
            seen.simple_picture = s.simple_picture;
        }
        SimpleRow::Hdr => seen.simple_hdr = simple_effective_hdr(s),
    }
    Some(seen)
}

pub(super) fn draw_video_sections(
    ui: &mut Ui,
    view: &View<'_>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let display = ctx.display;
    let tv = rows.tv;
    let wayland = ctx.wayland;
    let open = ctx.open;
    let vrr_capable = ctx.vrr_capable;
    let mobile_shown = ctx.mobile_shown;
    let mut mobile_limit = ctx.mobile_limit;
    let custom_size_on = &mut *ctx.custom_size_on;
    let custom_fps_on = &mut *ctx.custom_fps_on;
    let probe_device = ctx.probe_device;
    let screen = ctx.screen;
    // "Customized only" lists the settings these choices write, in their own sections.
    if !ctx.layered && !rows.customized_only() && (open == QUICK_SETTINGS || rows.searching()) {
        rows.section(ui, QUICK_SETTINGS);
        if !ctx.hdr_probed {
            if let Some(probe) = ctx.hdr_display_probe {
                ctx.hdr_display = probe();
            }
            ctx.hdr_probed = true;
        }
        let caps = simple_caps(&display, ctx.hdr_display, vrr_capable);
        let windowed = crate::platform_hooks::hooks().windowed_stream(s.window_mode);
        // Stream smoothness (with contextual Pacing diagram on deliberate interaction)
        let own = quick_of_profile(
            ui,
            rows,
            s,
            SimpleRow::Smoothness,
            &display,
            &caps,
            vrr_capable,
        );
        let seen = own.as_ref().unwrap_or(s);
        let (mut choices, _) = simple_state(seen, &display, &caps, vrr_capable);
        let smoothness_custom =
            simple_row_custom(seen, &display, &caps, vrr_capable, SimpleRow::Smoothness);
        let smoothness_text = if smoothness_custom {
            tr("Custom")
        } else {
            tr(simple_smoothness_name(choices.smoothness))
        };
        let pacing_pic = settings_previews::recommended_pacing_picture(s, vrr_capable, windowed);
        rows.preview_with(Preview::FramePacing, pacing_pic, smoothness_text);
        if smoothness_custom {
            // No stop is marked then.
            rows.note(tr("Custom").to_owned(), *ON_SURFACE);
        }
        rows.custom_reset(
            simple_smoothness_name(simple::Smoothness::Auto),
            smoothness_custom || choices.smoothness != simple::Smoothness::Auto,
        );
        rows.defer_reset();
        rows.line = Some(pacing_stops::Line {
            id: "simple-smoothness",
            stops: SMOOTHNESS.len(),
        });
        setting_row(
            ui,
            s,
            rows,
            &["simple_smoothness"],
            "Stream smoothness",
            "Auto uses VRR when available or tear-free V-Sync. Balanced paces to the stream’s rate with the newest frame. Smoothest prioritizes even motion with extra delay; Low delay turns V-Sync and VRR off to show frames immediately.",
            |ui, s| {
                let labels = SMOOTHNESS.map(|value| tr(simple_smoothness_name(value)));
                let at = SMOOTHNESS.iter().position(|v| *v == choices.smoothness);
                let (picked, response) = pacing_stops::Stops {
                    id: "simple-smoothness",
                    name: tr("Stream smoothness"),
                    labels: &labels,
                    current: at.filter(|_| !smoothness_custom),
                    auto_first: true,
                    tv,
                }
                .show(ui);
                if let Some(at) = picked {
                    choices.smoothness = SMOOTHNESS[at];
                    ui.data_mut(|d| d.insert_temp(smoothness_picked(), choices.smoothness));
                    simple_apply_row(s, &display, &caps, choices, SimpleRow::Smoothness);
                }
                response
            },
        );
        if rows.take_reset() && !rows.release("simple_smoothness", s) {
            choices.smoothness = simple::Smoothness::Auto;
            simple_apply_row(s, &display, &caps, choices, SimpleRow::Smoothness);
        }
        // Picture quality
        let own = quick_of_profile(
            ui,
            rows,
            s,
            SimpleRow::Picture,
            &display,
            &caps,
            vrr_capable,
        );
        let seen = own.as_ref().unwrap_or(s);
        let (mut choices, _) = simple_state(seen, &display, &caps, vrr_capable);
        let picture_custom =
            simple_row_custom(seen, &display, &caps, vrr_capable, SimpleRow::Picture);
        let picture_text = if picture_custom {
            tr("Custom")
        } else {
            tr(simple_picture_name(choices.picture))
        };
        rows.custom_reset(
            simple_picture_name(simple::Picture::Auto),
            picture_custom || choices.picture != simple::Picture::Auto,
        );
        rows.defer_reset();
        setting_row(
            ui,
            s,
            rows,
            &["simple_picture"],
            "Picture quality",
            "Controls stream bitrate. Best uses more bandwidth for a sharper image; Save data uses less and scales quality down on weak networks.",
            |ui, s| {
                let (response, picked) = widgets::choice_with_text(
                    ui,
                    "simple-picture",
                    picture_text,
                    &mut choices.picture,
                    simple::Picture::ALL,
                    |value| tr(simple_picture_name(value)),
                );
                if picked {
                    simple_apply_row(s, &display, &caps, choices, SimpleRow::Picture);
                }
                response
            },
        );
        if rows.take_reset() && !rows.release("simple_picture", s) {
            choices.picture = simple::Picture::Auto;
            simple_apply_row(s, &display, &caps, choices, SimpleRow::Picture);
        }
        // The size and rate the next stream asks for, with a direct jump to Video, where they change.
        const SCREEN: &str = "simple_screen";
        rows.action(SCREEN);
        let mut jump_video = false;
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Screen",
            "Use this screen’s size and refresh rate or choose your own.",
            |ui, s| {
                let button = button(ui, None, tr("Details"), Tone::Quiet, Size::COMPACT);
                ctx.links.push((SCREEN, button.clone()));
                jump_video = button.clicked();
                ui.label(RichText::new(next_stream(s, display)).color(*ON_SURFACE_VARIANT));
                button
            },
        );
        if jump_video {
            ctx.jump_section = Some((en("Video"), Some(SCREEN)));
        }
        // HDR (with contextual HDR tone ramp on deliberate interaction)
        let own = quick_of_profile(ui, rows, s, SimpleRow::Hdr, &display, &caps, vrr_capable);
        let of_profile = own.is_some();
        let seen = own.as_ref().unwrap_or(s);
        let (mut choices, _) = simple_state(seen, &display, &caps, vrr_capable);
        let hdr_custom = simple_row_custom(seen, &display, &caps, vrr_capable, SimpleRow::Hdr);
        // A profile holds the switch alone, which is no Auto (`app_types::hdr_is_auto`).
        let hdr_name = |value| match value {
            simple::Hdr::Auto if of_profile => tr("On"),
            value => tr(simple_hdr_name(value)),
        };
        let hdr_text = if hdr_custom {
            tr("Custom")
        } else {
            hdr_name(choices.hdr)
        };
        let hdr_pic =
            settings_previews::recommended_hdr_picture(s, hdr_custom, choices.hdr, ctx.hdr_display);
        rows.preview_with(Preview::Hdr, hdr_pic, hdr_text);
        rows.defer_reset();
        setting_row(
            ui,
            s,
            rows,
            &["simple_hdr"],
            "HDR",
            "Enables brighter highlights and richer color on HDR displays. Auto turns HDR on only when your screen, decoder, and PC all support it.",
            |ui, s| {
                let (response, picked) = widgets::choice_with_text(
                    ui,
                    "simple-hdr",
                    hdr_text,
                    &mut choices.hdr,
                    simple::Hdr::ALL,
                    hdr_name,
                );
                if picked && of_profile {
                    s.hdr = choices.hdr == simple::Hdr::Auto;
                } else if picked {
                    simple_apply_row(s, &display, &caps, choices, SimpleRow::Hdr);
                }
                response
            },
        );
        if rows.take_reset() && !rows.release("simple_hdr", s) {
            choices.hdr = simple::Hdr::Off;
            simple_apply_row(s, &display, &caps, choices, SimpleRow::Hdr);
        }
        // This resets settings outside this section too, so explain the scope before applying it.
        rows.action("simple_back");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Reset stream settings",
            "Restore recommended video settings. Console mode stays the same.",
            |ui, _| {
                let response = button(
                    ui,
                    Some(Icon::Refresh),
                    tr("Reset"),
                    Tone::Quiet,
                    Size::COMPACT,
                );
                ctx.reset_stream = response.clicked();
                ctx.links.push((STREAM_RESET_LINK, response.clone()));
                response
            },
        );
    }

    rows.section(ui, en("Video"));
    let native_scale = crate::stream_types::normalize_native_scale(s.native_scale);
    let native = trf("Native ({} × {})", &[&display.width, &display.height]);
    let scaled_label = |pct: u32| {
        let (w, h) = crate::stream_types::scaled_native_resolution(display, pct);
        trf("Native {}% ({} × {})", &[&pct, &w, &h])
    };
    let is_native = s.width == 0 || s.height == 0;
    // iPhone Duo has one more size, named after the phone.
    let duo_size = safe_area::duo(ui.ctx()).map(|_| DUO_RESOLUTION);
    let offered = |size: (u32, u32)| RESOLUTIONS.contains(&size) || duo_size == Some(size);
    let duo_label = |(w, h): (u32, u32)| format!("iPhone Duo ({w} × {h})");
    let custom_size =
        !is_native && (*custom_size_on == Some(screen) || !offered((s.width, s.height)));
    let current = if is_native {
        if native_scale == 100 {
            native.clone()
        } else {
            scaled_label(native_scale)
        }
    } else if custom_size {
        trf("Custom ({} × {})", &[&s.width, &s.height])
    } else if duo_size == Some((s.width, s.height)) {
        duo_label((s.width, s.height))
    } else {
        trf("{} × {}", &[&s.width, &s.height])
    };
    let mut chose = None;
    setting_row(
        ui,
        s,
        rows,
        &["width", "height", "native_scale"],
        "Resolution",
        "Video resolution sent by the PC. Higher looks sharper but needs more bandwidth and decoding power.",
        |ui, s| {
            // Taller than egui's default menu; it scrolls where the window is shorter.
            Combo::from_id_salt("resolution")
                .selected_text(current)
                .height(640.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(is_native && native_scale == 100, native)
                        .clicked()
                    {
                        ((s.width, s.height, s.native_scale), chose) = ((0, 0, 100), Some(false));
                    }
                    if let Some((w, h)) = duo_size
                        && ui
                            .selectable_label(
                                !is_native && !custom_size && (s.width, s.height) == (w, h),
                                duo_label((w, h)),
                            )
                            .clicked()
                    {
                        ((s.width, s.height, s.native_scale), chose) = ((w, h, 100), Some(false));
                    }
                    for pct in crate::stream_types::NATIVE_SCALES {
                        let (sw, sh) = crate::stream_types::scaled_native_resolution(display, pct);
                        if (sw, sh) != (display.width, display.height)
                            && ui
                                .selectable_label(
                                    is_native && native_scale == pct,
                                    scaled_label(pct),
                                )
                                .clicked()
                        {
                            ((s.width, s.height, s.native_scale), chose) =
                                ((0, 0, pct), Some(false));
                        }
                    }
                    for (w, h) in RESOLUTIONS {
                        if ui
                            .selectable_label(
                                !is_native && s.width == w && s.height == h,
                                format!("{w} × {h}"),
                            )
                            .clicked()
                        {
                            ((s.width, s.height, s.native_scale), chose) =
                                ((w, h, 100), Some(false));
                        }
                    }
                    if ui.selectable_label(custom_size, tr("Custom…")).clicked() {
                        if is_native {
                            (s.width, s.height) = crate::stream_types::scaled_native_resolution(
                                display,
                                native_scale,
                            );
                            s.native_scale = 100;
                        }
                        chose = Some(true);
                    }
                })
                .response
        },
    );
    if let Some(custom) = chose {
        *custom_size_on = custom.then_some(screen);
    }
    // Read again after the menu: a row drawn at Native or Display would clamp it to its range
    // (Native's 0x0 to 320x240, saved as a custom size). Stepping onto a preset keeps the row.
    if s.width != 0
        && s.height != 0
        && (*custom_size_on == Some(screen) || !offered((s.width, s.height)))
    {
        let before = (s.width, s.height);
        setting_row(
            ui,
            s,
            rows,
            &["width", "height", "native_scale"],
            "Custom resolution",
            "Width and height in pixels.",
            |ui, s| {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let width = step_value(ui, &mut s.width, 320..=7680, 16.0, |d| d);
                    name_for_readers(ui, &width, en("Width"), "");
                    ui.label("×");
                    let height = step_value(ui, &mut s.height, 240..=4320, 16.0, |d| d);
                    name_for_readers(ui, &height, en("Height"), "");
                })
                .response
            },
        );
        if (s.width, s.height) != before {
            *custom_size_on = Some(screen);
        }
    }
    let display_fps = display.refresh_hz.round() as u32;
    let custom_fps =
        s.fps != 0 && (*custom_fps_on == Some(screen) || !FRAME_RATES.contains(&s.fps));
    let fps_text = if s.fps == 0 {
        trf("Display ({} Hz)", &[&display_fps])
    } else if custom_fps {
        trf("Custom ({} fps)", &[&s.fps])
    } else {
        trf("{} fps", &[&s.fps])
    };
    // A TV streams at its panel's size and rate; above 4K60 it says the decoder may not keep up.
    if rows.tv {
        let (w, h, fps, _) = stream_mode(s, display);
        if super::tv::stream_may_fall_behind(w, h, fps) {
            rows.note(super::tv::fall_behind_warning().to_owned(), *WARN);
        }
    }
    let mut chose = None;
    setting_row(
        ui,
        s,
        rows,
        &["fps"],
        "Frame rate",
        "Higher frame rates look smoother and use more bandwidth and decoding power.",
        |ui, s| {
            Combo::from_id_salt("fps")
                .selected_text(fps_text)
                .height(640.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_value(&mut s.fps, 0, trf("Display ({} Hz)", &[&display_fps]))
                        .clicked()
                    {
                        chose = Some(false);
                    }
                    for fps in FRAME_RATES {
                        if ui
                            .selectable_value(&mut s.fps, fps, trf("{} fps", &[&fps]))
                            .clicked()
                        {
                            chose = Some(false);
                        }
                    }
                    if ui.selectable_label(custom_fps, tr("Custom…")).clicked() {
                        if s.fps == 0 {
                            s.fps = display_fps.clamp(*CUSTOM_FPS.start(), *CUSTOM_FPS.end());
                        }
                        chose = Some(true);
                    }
                })
                .response
        },
    );
    if let Some(custom) = chose {
        *custom_fps_on = custom.then_some(screen);
    }
    if s.fps != 0 && (*custom_fps_on == Some(screen) || !FRAME_RATES.contains(&s.fps)) {
        let before = s.fps;
        setting_row(
            ui,
            s,
            rows,
            &["fps"],
            "Custom frame rate",
            "Target frames per second.",
            |ui, s| step_value(ui, &mut s.fps, CUSTOM_FPS, 1.0, |d| d.suffix(" fps")),
        );
        if s.fps != before {
            *custom_fps_on = Some(screen);
        }
    }
    super::bitrate::row(ui, s, rows, display);
    rows.preview(Preview::Hdr);
    setting_row(
        ui,
        s,
        rows,
        &["hdr"],
        "HDR",
        "Enables HDR for brighter highlights and wider color. Requires an HDR display and HDR enabled on the PC.",
        |ui, s| {
            let response = toggle(ui, &mut s.hdr);
            // Turned on by hand is more than Recommended's Auto: a stream that cannot show HDR
            // says why instead of going on in SDR (`app_types::hdr_is_auto`).
            if response.changed() && s.hdr {
                s.simple_hdr = simple::Hdr::Off;
            }
            response
        },
    );
    if ctx.hdr_switchable && !ctx.layered {
        setting_row(
            ui,
            s,
            rows,
            &["hdr_screen_switch"],
            "Turn on this screen’s HDR for HDR streams",
            "Switches HDR on in Windows when a stream with HDR turned on starts, and off again afterwards. The screen may go black briefly both times. With HDR on Auto, Windows stays as it is.",
            |ui, s| toggle(ui, &mut s.hdr_screen_switch),
        );
    }
    if rows.ios {
        rows.requires(s.hdr, "hdr", en("HDR"), || {
            trf("Not used without {}", &[&tr("HDR")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["hdr_max_brightness"],
            "Max brightness in HDR",
            "Temporarily raises display brightness during HDR streams for peak highlights and restores it afterward.",
            |ui, s| toggle(ui, &mut s.hdr_max_brightness),
        );
        setting_row(
            ui,
            s,
            rows,
            &["hdr_white_nits"],
            "HDR white level",
            "How many nits of an HDR picture show as normal white. Lower is brighter but blends bright detail together. Leave it on 203 unless HDR looks too dark.",
            |ui, s| {
                slider(
                    ui,
                    &mut s.hdr_white_nits,
                    nightjar_policy::hdr_white::MIN_NITS..=nightjar_policy::hdr_white::MAX_NITS,
                    1.0,
                    |nits| trf("{} nits", &[&nits.round()]),
                    |rail| rail.step_by(1.0),
                    |field| field.suffix(" nits"),
                )
            },
        );
        rows.always();
    }
    if rows.ios {
        setting_row(
            ui,
            s,
            rows,
            &["mobile_bitrate_kbps"],
            "Mobile data bitrate cap",
            "Maximum bitrate used on mobile data or metered hotspots to save data. Off sets no limit.",
            |ui, s| {
                let cur = s.mobile_bitrate_kbps;
                Combo::from_id_salt("ios-mobile-bitrate")
                    .selected_text(mobile_bitrate_name(cur))
                    .show_ui(ui, |ui| {
                        let listed = MOBILE_BITRATES_KBPS.contains(&cur);
                        for kbps in MOBILE_BITRATES_KBPS
                            .into_iter()
                            .chain((!listed).then_some(cur))
                        {
                            ui.selectable_value(
                                &mut s.mobile_bitrate_kbps,
                                kbps,
                                mobile_bitrate_name(kbps),
                            );
                        }
                    })
                    .response
            },
        );
    } else if mobile_shown {
        rows.action("mobile_bitrate");
        rows.held = mobile_limit != 0;
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Mobile data bitrate cap",
            "Maximum bitrate used on mobile data or metered hotspots to save data. Off sets no limit.",
            |ui, _| {
                Combo::from_id_salt("mobile-bitrate")
                    .selected_text(mobile_bitrate_name(mobile_limit))
                    .show_ui(ui, |ui| {
                        // A cap set to another value on the Profiles page stays on the list.
                        let listed = MOBILE_BITRATES_KBPS.contains(&mobile_limit);
                        for kbps in MOBILE_BITRATES_KBPS
                            .into_iter()
                            .chain((!listed).then_some(mobile_limit))
                        {
                            ui.selectable_value(&mut mobile_limit, kbps, mobile_bitrate_name(kbps));
                        }
                    })
                    .response
            },
        );
    }
    if !ctx.layered {
        rows.action("hdr_calibration");
        let summary = ctx.hdr_calibration_summary.clone();
        setting_row(
            ui,
            s,
            rows,
            &[],
            "HDR display calibration",
            "Measure this display's black floor, peak brightness, and full-frame brightness so Rubylight matches virtual display HDR metadata and tone mapping.",
            |ui, _| {
                ui.horizontal(|ui| {
                    // From the row's end: the button stands there, as on every row.
                    let button = quiet_button(ui, "Calibrate");
                    if button.clicked() {
                        ctx.open_hdr_calibration = true;
                    }
                    ctx.links.push(("hdr-calibration-link", button.clone()));
                    ui.label(
                        RichText::new(&summary)
                            .font(regular(text::LABEL))
                            .color(*ON_SURFACE_VARIANT),
                    );
                    button
                })
                .inner
            },
        );
        rows.action("color_lut");
        let lut_summary = ctx.color_lut_summary.clone();
        setting_row(
            ui,
            s,
            rows,
            &[],
            "3D LUT color calibration",
            "Apply a per-display Adobe .cube 3D LUT for SDR or HDR10 streams without altering Nightjar's menus or overlays.",
            |ui, _| {
                ui.horizontal(|ui| {
                    // From the row's end: the button stands there, as on every row.
                    let button = quiet_button(ui, "Configure");
                    if button.clicked() {
                        ctx.open_color_lut = true;
                    }
                    ctx.links.push((COLOR_LUT_LINK, button.clone()));
                    ui.label(
                        RichText::new(&lut_summary)
                            .font(regular(text::LABEL))
                            .color(*ON_SURFACE_VARIANT),
                    );
                    button
                })
                .inner
            },
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["frame_warp"],
        "Frame Warp",
        "Makes camera turns feel quicker. The picture moves with your mouse or stick before the PC’s next frame arrives. Rubylight learns each game first, so it starts working after a little play. May replace upscaling. Needs a compatible PC.",
        |ui, s| toggle(ui, &mut s.frame_warp),
    );
    setting_row(
        ui,
        s,
        rows,
        &["motion_cover"],
        "Smooth over lost frames",
        "Keeps the camera moving through brief gaps on a compatible PC. Edges may blur, and direct scanout and MetalFX stay off even on a clean link.",
        |ui, s| toggle(ui, &mut s.motion_cover),
    );
    setting_row(
        ui,
        s,
        rows,
        &["frame_generation"],
        "Frame generation on this device",
        "Makes motion smoother when your screen is faster than the stream, such as 60 fps on 120 Hz. It doesn’t make controls respond sooner. With Frame Warp on, your own turns are smoothed by Frame Warp. Other camera movement, such as strafing or cutscenes, may look less smooth. Fast scenes may show small errors, and it uses more power. Needs Balanced frame pacing, which can add a little delay.",
        |ui, s| {
            let selected = s.frame_generation;
            Combo::from_id_salt("frame-generation")
                .selected_text(tr(selected.label()))
                .show_ui(ui, |ui| {
                    for each in crate::config::FrameGeneration::offered(selected) {
                        ui.selectable_value(&mut s.frame_generation, each, tr(each.label()));
                    }
                })
                .response
        },
    );
    // What it needs, right under it: most computers but Windows start with Low latency.
    let vrr_used =
        s.vrr && vrr_capable && !crate::platform_hooks::hooks().windowed_stream(s.window_mode);
    if s.frame_generation_rests(vrr_used) {
        rows.note(
            trf(
                "Frame generation is not used with {}. Balanced turns V-Sync on and shows the newest frame at each refresh.",
                &[&tr(s.frame_pacing.label())],
            ),
            *WARN,
        );
        rows.held = true;
        rows.action("frame_generation_pacing");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Frame pacing for frame generation",
            "",
            |ui, s| {
                let button = quiet_button(ui, "Switch to Balanced");
                if button.clicked() {
                    s.pace_for_frame_generation();
                }
                button
            },
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["adaptive_quality"],
        "Adaptive quality",
        "On compatible PCs, lowers the resolution or frame rate when the stream struggles and restores it when stable.",
        |ui, s| {
            Combo::from_id_salt("quality")
                .selected_text(tr(s.adaptive_quality.label()))
                .show_ui(ui, |ui| {
                    for mode in [
                        crate::config::QualityMode::Off,
                        crate::config::QualityMode::Motion,
                        crate::config::QualityMode::Detail,
                        crate::config::QualityMode::Battery,
                    ] {
                        ui.selectable_value(&mut s.adaptive_quality, mode, tr(mode.label()));
                    }
                })
                .response
        },
    );
    let quality = s.adaptive_quality != crate::config::QualityMode::Off;
    let without_quality = || trf("Not used without {}", &[&tr("Adaptive quality")]);
    rows.unused(quality, without_quality);
    setting_row(
        ui,
        s,
        rows,
        &["quality_min_short_edge"],
        "Minimum resolution",
        "Lowest resolution Adaptive quality will drop to.",
        |ui, s| {
            widgets::choice(
                ui,
                "quality-min-size",
                &mut s.quality_min_short_edge,
                nightjar_policy::quality::MIN_SHORT_EDGE_CHOICES,
                short_edge_name,
            )
        },
    );
    rows.unused(quality, without_quality);
    setting_row(
        ui,
        s,
        rows,
        &["quality_min_fps"],
        "Minimum frame rate",
        "Lowest frame rate Adaptive quality will drop to.",
        |ui, s| {
            widgets::choice(
                ui,
                "quality-min-fps",
                &mut s.quality_min_fps,
                nightjar_policy::quality::MIN_FPS_CHOICES,
                |fps| trf("{} fps", &[&fps]),
            )
        },
    );
    rows.always();
    // Only a Wayland desktop's HDR description has the choice; Windows maps HDR itself.
    if cfg!(target_os = "linux") {
        rows.when(wayland);
        rows.requires(s.hdr, "hdr", en("HDR"), || {
            trf("Not used without {}", &[&tr("HDR")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["hdr_desktop_brightness"],
            "Match desktop HDR brightness",
            "Scales HDR stream brightness with your desktop brightness slider. Off shows the PC's native HDR brightness.",
            |ui, s| toggle(ui, &mut s.hdr_desktop_brightness),
        );
        rows.always();
    }
    // A PC's own settings and a game's on it offer its image enhancements where its host
    // reports them (NvidiaEnhancements); they override the PC's app setting for this
    // device's streams.
    let enhancements = match screen {
        Screen::HostSettings(id) | Screen::AppSettings(id) => view
            .hosts
            .get(id)
            .and_then(|h| h.info.as_ref())
            .map_or(0, |i| i.capabilities.nvidia_enhancements()),
        Screen::Settings => view
            .hosts
            .list
            .iter()
            .filter_map(|h| h.info.as_ref())
            .fold(0, |acc, i| acc | i.capabilities.nvidia_enhancements()),
        _ => 0,
    };
    rows.when(enhancements & rubylight_protocol::nvidia_enhance::RTX_HDR != 0);
    setting_row(
        ui,
        s,
        rows,
        &["rtx_hdr"],
        "RTX HDR",
        "Uses NVIDIA RTX HDR on the PC to convert SDR games into HDR.",
        |ui, s| enhancement_choice(ui, "rtx-hdr", &mut s.rtx_hdr),
    );
    rows.always();
    rows.when(enhancements & rubylight_protocol::nvidia_enhance::RTX_VIDEO != 0);
    setting_row(
        ui,
        s,
        rows,
        &["rtx_video"],
        "RTX Video",
        "Uses NVIDIA RTX Video on the PC to sharpen and clean up video before encoding. Adds delay to every picture, more at higher resolutions.",
        |ui, s| enhancement_choice(ui, "rtx-video", &mut s.rtx_video),
    );
    rows.always();

    rows.section(ui, en("Display & image"));
    // A Mac's Own Space is the whole app's, decided at start (`sdl::fullscreen_spaces`), so only
    // the main settings offer it.
    let own_space = cfg!(target_os = "macos") && !ctx.layered;
    let window_help = if own_space {
        format!(
            "{} {}",
            tr(
                "Fullscreen switches display mode for lowest latency; Borderless fills the screen without changing display mode; Windowed runs in a normal window."
            ),
            tr("Own Space puts the stream in its own macOS Space below the display notch."),
        )
    } else {
        tr("Fullscreen switches display mode for lowest latency; Borderless fills the screen without changing display mode; Windowed runs in a normal window.").to_owned()
    };
    setting_row(
        ui,
        s,
        rows,
        &["window_mode"],
        "Window mode",
        &window_help,
        |ui, s| {
            let modes = window_modes(cfg!(target_os = "macos"), ctx.layered);
            widgets::choice(
                ui,
                "window",
                &mut s.window_mode,
                modes.iter().copied(),
                window_name,
            )
        },
    );
    // SDL takes Spaces on or off only at start: a change to or from Own Space waits for a restart.
    if needs_own_space_restart(
        cfg!(target_os = "macos"),
        ctx.layered,
        s.window_mode,
        (crate::platform_hooks::hooks().fullscreen_spaces)(),
    ) {
        rows.action("restart_nightjar");
        let mut restart = false;
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Restart Nightjar",
            "Restart Nightjar to apply the Own Space change.",
            |ui, _| {
                let button = quiet_button(ui, "Restart now");
                restart = button.clicked();
                button
            },
        );
        ctx.restart |= restart;
    }
    rows.preview(Preview::VideoSize);
    setting_row(
        ui,
        s,
        rows,
        &["video_scaling"],
        "Video scaling",
        "How video fits different aspect ratios: Fit adds black bars, Fill crops edges, Stretch fills without bars, and 1:1 shows unscaled pixels.",
        |ui, s| {
            use crate::config::VideoScaling;
            widgets::choice(
                ui,
                "video-scaling",
                &mut s.video_scaling,
                [
                    VideoScaling::Fit,
                    VideoScaling::Fill,
                    VideoScaling::Stretch,
                    VideoScaling::Native,
                ],
                |v| tr(v.label()),
            )
        },
    );
    if rows.ios {
        setting_row(
            ui,
            s,
            rows,
            &["stream_orientation"],
            "Stream orientation",
            "Lock the screen orientation while streaming or let it follow your device.",
            |ui, s| {
                use nightjar_policy::touch_modes::StreamOrientation as O;
                Combo::from_id_salt("stream-orientation")
                    .selected_text(tr(super::ios::orientation_name(s.stream_orientation)))
                    .show_ui(ui, |ui| {
                        for mode in [
                            O::Auto,
                            O::Landscape,
                            O::Portrait,
                            O::Rotate,
                            O::ReverseLandscape,
                            O::LandscapeFlip,
                        ] {
                            ui.selectable_value(
                                &mut s.stream_orientation,
                                mode,
                                tr(super::ios::orientation_name(mode)),
                            );
                        }
                    })
                    .response
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["safe_area_fit"],
            "Avoid display cutouts",
            "Inset stream video inside the safe area so notches, Dynamic Island, and the home bar do not cover the picture.",
            |ui, s| toggle(ui, &mut s.safe_area_fit),
        );
        setting_row(
            ui,
            s,
            rows,
            &["flip_screen"],
            "Flip screen",
            "Rotate the stream picture 180° for upside-down mounts or grips.",
            |ui, s| toggle(ui, &mut s.flip_screen),
        );
        // For the whole app: a game or a PC has no choice of its own.
        if rows.layer.is_none() {
            setting_row(
                ui,
                s,
                rows,
                &["external_display"],
                "Stream on a connected monitor",
                "Shows the stream full screen on a monitor or TV connected by cable or AirPlay, at its resolution, refresh rate and HDR. This screen becomes the touchpad. Off: iOS mirrors this screen.",
                |ui, s| toggle(ui, &mut s.external_display),
            );
        }
    }
    // Straight to the display, without a desktop, nothing would turn the screen off.
    rows.when(!(crate::platform_hooks::hooks().kms_active)());
    setting_row(
        ui,
        s,
        rows,
        &["screen_timeout_minutes"],
        "Screen during a stream",
        "Always on keeps the screen on for the whole stream. With a time, your system's own screen timeout or screensaver takes over after that long without input, and any input keeps the screen on again. The stream keeps running.",
        |ui, s| {
            let current = nightjar_policy::screen_rest::choice_min(s.screen_timeout_minutes);
            let mut minutes = current;
            let response = widgets::choice(
                ui,
                "screen-timeout",
                &mut minutes,
                nightjar_policy::screen_rest::SCREEN_TIMEOUT_CHOICES_MIN,
                screen_timeout_name,
            );
            if minutes != current {
                s.screen_timeout_minutes = minutes;
            }
            response
        },
    );
    rows.always();
    let windowed = crate::platform_hooks::hooks().windowed_stream(s.window_mode);
    let windowed_vrr_fallback = s.vrr && vrr_capable && windowed;
    let mac_vrr_own_space_hint = vrr_capable
        && !windowed_vrr_fallback
        && mac_vrr_needs_own_space(
            cfg!(target_os = "macos"),
            ctx.layered,
            s.window_mode,
            (crate::platform_hooks::hooks().fullscreen_spaces)(),
        );
    rows.when(vrr_capable);
    if windowed_vrr_fallback {
        rows.note(
            tr("In Windowed mode, Variable refresh rate falls back to your V-Sync setting.")
                .to_owned(),
            *ON_SURFACE_VARIANT,
        );
    } else if mac_vrr_own_space_hint {
        rows.note(
            tr("Choose Own Space as the window mode to use it.").to_owned(),
            *ON_SURFACE_VARIANT,
        );
    }
    let vrr_help = if vrr_tear_free_applies() {
        en(
            "Syncs G-Sync, FreeSync, or adaptive displays to incoming frames (replaces Frame pacing). On prevents tearing with even motion; Fastest shows frames immediately and may tear.",
        )
    } else {
        en(
            "Syncs G-Sync, FreeSync, or adaptive displays to incoming frames (replaces Frame pacing).",
        )
    };
    setting_row(
        ui,
        s,
        rows,
        &["vrr", "vrr_tear_free"],
        "Variable refresh rate",
        vrr_help,
        |ui, s| {
            if vrr_tear_free_applies() {
                let current = vrr_choice(s);
                let mut choice = current;
                let response =
                    widgets::choice(ui, "vrr", &mut choice, VrrChoice::OFFERED, vrr_choice_name);
                if choice != current {
                    set_vrr_choice(s, choice);
                }
                response
            } else {
                toggle(ui, &mut s.vrr)
            }
        },
    );
    if cfg!(all(target_os = "macos", target_arch = "aarch64"))
        && vrr_capable
        && s.vrr
        && !ctx.layered
    {
        mac_vrr_awake_row(ui, s, rows);
    }
    rows.always();
    let vrr = s.vrr && vrr_capable;
    let vrr_active = vrr && !windowed;
    rows.requires(!vrr_active, "vrr", en("Variable refresh rate"), || {
        not_used_with(tr("Variable refresh rate"))
    });
    if !vrr_active && !s.vsync && s.frame_pacing.forces_vsync() {
        rows.note(
            trf("Not used without {}", &[&tr("V-Sync")]),
            *ON_SURFACE_VARIANT,
        );
    }
    // A main row beside Variable refresh rate, as on Android.
    rows.preview(Preview::FramePacing);
    rows.line = Some(pacing_stops::Line {
        id: "frame-pacing",
        stops: FramePacing::ALL.len(),
    });
    setting_row(
        ui,
        s,
        rows,
        &["frame_pacing"],
        "Frame pacing",
        if cfg!(windows) {
            en(
                "Balanced, the default, gives each frame its own refresh for more even motion, up to half a screen refresh later (about 8 ms at 60 Hz, 4 ms at 120 Hz). Low latency shows frames immediately with V-Sync off, or at the next refresh with V-Sync on. Smoothest video queues frames in order for steadier motion with extra delay. Ultra low latency holds no frame back for even motion, so motion can be less even.",
            )
        } else if cfg!(target_vendor = "apple") {
            en(
                "Low latency shows frames immediately with V-Sync off, or at the next refresh with V-Sync on. Balanced paces to the stream’s frame rate using the newest frame. Smoothest video queues frames in order for steadier motion with extra delay.",
            )
        } else {
            en(
                "Low latency shows frames immediately with V-Sync off, or at the next refresh with V-Sync on. Balanced paces to the stream’s frame rate using the newest frame. Smoothest video queues frames in order for steadier motion with extra delay. Ultra low latency holds no frame back for even motion, so motion can be less even.",
            )
        },
        |ui, s| {
            let before = s.frame_pacing;
            let labels: Vec<&str> = FramePacing::ALL.iter().map(|p| tr(p.label())).collect();
            let (picked, response) = pacing_stops::Stops {
                id: "frame-pacing",
                name: tr("Frame pacing"),
                labels: &labels,
                current: FramePacing::ALL.iter().position(|p| *p == before.offered()),
                auto_first: false,
                tv,
            }
            .show(ui);
            if let Some(picked) = picked.map(|at| FramePacing::ALL[at])
                && picked != before.offered()
            {
                s.frame_pacing = picked;
            }
            // Picking a refresh-paced mode turns V-Sync on as its default; the user can still flip
            // V-Sync off below to override to immediate presentation.
            if s.frame_pacing != before && s.frame_pacing.forces_vsync() {
                s.vsync = true;
            }
            response
        },
    );
    rows.always();
    rows.group(en("Refresh rate"));
    // V-Sync stays whatever leaves it unused, since people look for it by name; the two switches that
    // belong to it leave with V-Sync off.
    if vrr_active {
        rows.note(
            not_used_with(tr("Variable refresh rate")),
            *ON_SURFACE_VARIANT,
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["vsync"],
        "V-Sync",
        "Prevents screen tearing by syncing frames to display refreshes, adding slight latency. Turn off for lowest delay if tearing is acceptable.",
        |ui, s| toggle(ui, &mut s.vsync),
    );
    // VRR can turn out unavailable once the stream runs, and V-Sync takes over then.
    let without_vsync = || trf("Not used without {}", &[&tr("V-Sync")]);
    let with_vrr = || not_used_with(tr("Variable refresh rate"));
    if !fractional_vsync_applies(&video_driver()) {
        rows.applies(false, || {
            tr("Not used: this desktop doesn’t report when pictures are shown").to_owned()
        });
    } else if !s.vsync {
        rows.applies(false, without_vsync);
    } else if s.frame_pacing.never_holds() {
        rows.applies(false, || not_used_with(tr(s.frame_pacing.label())));
    } else if vrr_active {
        rows.unused(false, with_vrr);
    } else if let Some(reason) = fractional_vsync_display_reason(
        s,
        &display,
        ctx.fullscreen_modes,
        cfg!(windows),
        (crate::platform_hooks::hooks().kms_active)(),
    ) {
        rows.note(reason, *ON_SURFACE_VARIANT);
    }
    setting_row(
        ui,
        s,
        rows,
        &["fractional_vsync"],
        "Fractional V-Sync",
        "Shows frames evenly on fixed displays running at two, three or four times the stream rate, such as 60 fps on a 120 Hz screen. This adds a little delay. Other refresh rates and VRR are unaffected.",
        |ui, s| toggle(ui, &mut s.fractional_vsync),
    );
    if rows.tv && !rows.apple_tv {
        rows.always();
    } else if s.vsync {
        rows.unused(!vrr_active, with_vrr);
    } else {
        rows.applies(false, without_vsync);
    }
    setting_row(
        ui,
        s,
        rows,
        &["phase_lock"],
        "Display phase lock",
        if rows.tv && !rows.apple_tv {
            en(
                "On LG TVs that report their refresh rate, a compatible PC can time frames to reduce delay and stutter. Leave this off if playback gets worse.",
            )
        } else {
            en(
                "Reports display refresh timing to a compatible PC so frames arrive right before scanout, lowering latency and stutter. Leave on unless display refresh timing is unstable.",
            )
        },
        |ui, s| toggle(ui, &mut s.phase_lock),
    );
    rows.always();
    rows.group(en("Image"));
    // The card follows the sharpness of the row under it too.
    rows.preview(Preview::Upscaling);
    setting_row(
        ui,
        s,
        rows,
        &["upscaling"],
        en("Upscaling"),
        &if cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )) {
            format!(
                "{} {}",
                tr(
                    "How lower-resolution streams are scaled up. FSR and SGSR sharpen edges using slightly more GPU power (SDR only)."
                ),
                tr("MetalFX also sharpens edges with a few milliseconds of extra latency.")
            )
        } else {
            tr("How lower-resolution streams are scaled up. FSR and SGSR sharpen edges using slightly more GPU power (SDR only).").to_owned()
        },
        |ui, s| {
            Combo::from_id_salt("upscaling")
                .selected_text(tr(s.upscaling.label()))
                .show_ui(ui, |ui| {
                    // AI enhancement is offered only where the GPU's probe finds the vendor's super
                    // resolution or RTX Video HDR. It loads the AMF runtime, so it runs once per
                    // renderer device, in the background, when the menu is first opened.
                    let probe = (crate::platform_hooks::hooks().enhance_probe)(probe_device);
                    if probe.is_none() {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    let ai_offered = probe == Some(true);
                    for mode in [
                        crate::config::Upscaling::Bilinear,
                        crate::config::Upscaling::Fsr1,
                        crate::config::Upscaling::Sgsr1,
                        crate::config::Upscaling::Ai,
                        crate::config::Upscaling::MetalFx,
                    ] {
                        if mode == crate::config::Upscaling::Ai
                            && !ai_offered
                            && s.upscaling != mode
                        {
                            continue;
                        }
                        if mode == crate::config::Upscaling::MetalFx
                            && !(crate::platform_hooks::hooks().metalfx_supported)()
                            && s.upscaling != mode
                        {
                            continue;
                        }
                        ui.selectable_value(&mut s.upscaling, mode, tr(mode.label()));
                    }
                })
                .response
        },
    );
    let upscaler = tr(s.upscaling.label());
    rows.applies(s.upscaling.is_shader(), || {
        trf("Not used with {}", &[&upscaler])
    });
    let mut sharpness_changed = false;
    setting_row(
        ui,
        s,
        rows,
        &["upscale_sharpness"],
        "Upscaling sharpness",
        "Sharpness strength for FSR or SGSR. Lower if edges show bright halos.",
        |ui, s| {
            let r = slider(
                ui,
                &mut s.upscale_sharpness,
                0..=100,
                5.0,
                percent,
                |rail| rail,
                |field| field.suffix("%"),
            );
            sharpness_changed = r.changed();
            r
        },
    );
    if sharpness_changed {
        rows.reveal_preview("upscaling");
    }
    rows.always();
    rows.requires(
        matches!(
            s.video_scaling,
            crate::config::VideoScaling::Fit | crate::config::VideoScaling::Native
        ),
        "video_scaling",
        en("Video scaling"),
        || not_used_with(tr(s.video_scaling.label())),
    );
    let mut position_changed = false;
    setting_row(
        ui,
        s,
        rows,
        &["align_video_top"],
        "Video position",
        "Places Fit or 1:1 video in the center or aligned to the top of the screen.",
        |ui, s| {
            let before = s.align_video_top;
            let response = widgets::choice(
                ui,
                "video-position",
                &mut s.align_video_top,
                [false, true],
                video_position_name,
            );
            position_changed = s.align_video_top != before;
            response
        },
    );
    if position_changed {
        rows.reveal_preview("video_scaling");
    }
    rows.always();
    setting_row(
        ui,
        s,
        rows,
        &["full_range"],
        "Full color range",
        "Requests full 0-255 color range. Leave off unless both PC and display use full range, or blacks and highlights may clip.",
        |ui, s| toggle(ui, &mut s.full_range),
    );
    rows.group(en("PC display"));
    // A PC's own settings offer the arrangements only if its host takes them (HostDisplayModes);
    // the virtual display switch alone decides elsewhere.
    let test_host = if let Screen::HostSettings(id) = screen {
        view.hosts.get(id)
    } else {
        None
    };
    let availability = |feature| {
        test_host
            .and_then(|h| h.info.as_ref())
            .map_or(nightjar_policy::http::Availability::Unknown, |i| {
                i.capabilities.availability(feature)
            })
    };
    let modes = display_scale_gate(availability(
        nightjar_policy::http::Feature::HostDisplayModes,
    ));
    rows.display_modes = modes;
    // Such a PC streams as the switch says: a saved arrangement that implies otherwise says why
    // until a choice is made here.
    if !modes
        && s.host_display != HostDisplay::HostDefault
        && nightjar_policy::http::HostDisplay::from(s.host_display)
            .requests_virtual_display(s.virtual_display)
            != s.virtual_display
    {
        rows.note(
            trf(
                "This PC doesn’t take display arrangements: it streams as shown here, not as {}",
                &[&tr(host_display_name(s.host_display))],
            ),
            *ON_SURFACE_VARIANT,
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["host_display", "virtual_display"],
        "PC display mode",
        "Choose whether the PC uses its physical monitor or a virtual display and how monitors behave during the stream. Requires PC support.",
        |ui, s| {
            let current = display_choice(s, modes);
            // Taller than egui's default menu, so all eight choices show.
            Combo::from_id_salt("host-display")
                .selected_text(tr(display_choice_name(current)))
                .height(640.0)
                .show_ui(ui, |ui| {
                    for choice in DISPLAY_CHOICES
                        .into_iter()
                        .filter(|c| modes || c.0 == HostDisplay::HostDefault)
                    {
                        if ui
                            .selectable_label(choice == current, tr(display_choice_name(choice)))
                            .clicked()
                        {
                            pick_display_choice(s, choice);
                        }
                    }
                })
                .response
        },
    );
    rows.requires(
        display_choice(s, modes).1,
        "host_display",
        en("PC display mode"),
        || trf("Not used without {}", &[&tr("Virtual display")]),
    );
    setting_row(
        ui,
        s,
        rows,
        &["virtual_display_scale"],
        "PC render resolution",
        "Render resolution on the PC as a percentage of stream resolution. Above 100% supersamples for sharper detail; below 100% reduces GPU load.",
        |ui, s| {
            slider(
                ui,
                &mut s.virtual_display_scale,
                crate::config::RENDER_SCALE,
                5.0,
                percent,
                |rail| rail.step_by(5.0),
                |field| field.suffix("%"),
            )
        },
    );
    rows.always();
    // A PC's own settings offer it only if its host reads rlDisplayScale (DisplayScale).
    rows.when(display_scale_gate(availability(
        nightjar_policy::http::Feature::DisplayScale,
    )));
    setting_row(
        ui,
        s,
        rows,
        &["virtual_display_dpi"],
        "PC display scaling",
        "Windows text and UI scaling on the PC's virtual display without changing resolution. Raise if text looks too small.",
        |ui, s| {
            widgets::choice(
                ui,
                "virtual-display-dpi",
                &mut s.virtual_display_dpi,
                crate::config::DISPLAY_SCALES,
                display_scale_name,
            )
        },
    );
    rows.always();
    ctx.mobile_limit = mobile_limit;
}

/// Window choices offered on this platform and settings scope: Own Space is macOS main settings only.
pub(super) fn window_modes(macos: bool, layered: bool) -> &'static [WindowMode] {
    if macos && !layered {
        &[
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Space,
            WindowMode::Windowed,
        ]
    } else {
        &[
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Windowed,
        ]
    }
}

/// Whether the Restart Nightjar row should appear under Window (macOS main settings when Own Space
/// differs from what SDL started with).
pub(super) fn needs_own_space_restart(
    macos: bool,
    layered: bool,
    mode: WindowMode,
    fullscreen_spaces: bool,
) -> bool {
    macos && !layered && (mode == WindowMode::Space) != fullscreen_spaces
}

/// Whether `mode` on macOS does not get Real VRR (only Own Space — or Borderless on a layered page
/// while Nightjar is running with Own Space — gets macOS Adaptive-Sync direct scanout).
pub(in crate::ui) fn mac_vrr_needs_own_space(
    macos: bool,
    layered: bool,
    mode: WindowMode,
    fullscreen_spaces: bool,
) -> bool {
    macos
        && mode != WindowMode::Space
        && !(layered && fullscreen_spaces && mode == WindowMode::Borderless)
}

#[cfg_attr(
    not(any(test, all(target_os = "macos", target_arch = "aarch64"))),
    allow(dead_code)
)]
pub(super) fn mac_vrr_awake_row(ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>) {
    setting_row(
        ui,
        s,
        rows,
        &["mac_vrr_awake_core"],
        "Steadier frames on a variable refresh display",
        "Keeps a processor core awake while you play, so each picture is shown on time. Needs the charger, uses a little more power, and Activity Monitor shows one busy core. Off on battery and when the Mac gets hot.",
        |ui, s| toggle(ui, &mut s.mac_vrr_awake_core),
    );
}

/// Draws the macOS Display & image Variable refresh rate rows on a standalone preview canvas so
/// tests can capture the exact Apple Silicon layout on any host OS.
#[cfg(test)]
pub(in crate::ui) fn draw_mac_vrr_rows_preview(
    ui: &mut Ui,
    settings: &mut Settings,
    defaults: &'static Settings,
    open_previews: &mut Vec<&'static str>,
) {
    let mut rows = Rows {
        open: en("Display & image"),
        query: Query::default(),
        pass: 0,
        hits: Vec::new(),
        at: 0,
        also: None,
        found: [0; SECTION_COUNT],
        layer: None,
        screen: Screen::Settings,
        commands_offered: true,
        layer_id: Id::unique("mac-vrr-rows-preview"),
        display_modes: true,
        profile: None,
        sources: &[],
        own: "",
        tv: false,
        apple_tv: false,
        ios: false,
        touch_screen: false,
        section: en("Display & image"),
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
            width: 3840,
            height: 2160,
            refresh_hz: 180.0,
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
        open_previews,
        customized: None,
    };
    let window_help = format!(
        "{} {}",
        tr(
            "Fullscreen switches display mode for lowest latency; Borderless fills the screen without changing display mode; Windowed runs in a normal window."
        ),
        tr("Own Space puts the stream in its own macOS Space below the display notch."),
    );
    setting_row(
        ui,
        settings,
        &mut rows,
        &["window_mode"],
        "Window mode",
        &window_help,
        |ui, s| {
            let modes = window_modes(true, false);
            widgets::choice(
                ui,
                "window-mac-preview",
                &mut s.window_mode,
                modes.iter().copied(),
                window_name,
            )
        },
    );
    if mac_vrr_needs_own_space(true, false, settings.window_mode, false) {
        rows.note(
            tr("Choose Own Space as the window mode to use it.").to_owned(),
            *ON_SURFACE_VARIANT,
        );
    }
    setting_row(
        ui,
        settings,
        &mut rows,
        &["vrr", "vrr_tear_free"],
        "Variable refresh rate",
        "Syncs G-Sync, FreeSync, or adaptive displays to incoming frames (replaces Frame pacing).",
        |ui, s| toggle(ui, &mut s.vrr),
    );
    if settings.vrr {
        mac_vrr_awake_row(ui, settings, &mut rows);
    }
    rows.finish(ui);
}

/// The codec a TV shows for a PyroWave chosen on another device: the Automatic it streams with.
pub(super) fn tv_codec_name(codec: CodecPreference) -> String {
    debug_assert!(codec.is_pyrowave());
    format!(
        "{} ({})",
        codec_name(CodecPreference::Auto),
        tr("PyroWave isn’t available on a TV")
    )
}

/// The codec at the start of Expert, including on a PC, game or profile.
pub(super) fn draw_codec_row(
    ui: &mut Ui,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &SectionsCtx<'_, '_>,
) {
    let probe_device = ctx.probe_device;
    let (gpu_mode, ten_bit, auto_renderer) = (ctx.gpu_mode, ctx.ten_bit, ctx.auto_renderer);
    let gpu_probe =
        move |ui: &Ui| run_gpu_probe(ui, probe_device, gpu_mode, ten_bit, auto_renderer);
    // A TV without PyroWave (`tv::pyrowave_offered`) leaves it off the list, and a PyroWave saved
    // on another device reads as the Automatic the TV streams with.
    let tv = rows.tv;
    let pyrowave = super::tv::pyrowave_offered(tv);
    setting_row(
        ui,
        s,
        rows,
        &["codec"],
        en("Video codec"),
        en(
            "Video compression format. Leave on Automatic unless video stalls; try H.264 for widest compatibility.",
        ),
        |ui, s| {
            let shown = if !pyrowave && s.codec.is_pyrowave() {
                tv_codec_name(s.codec)
            } else {
                codec_name(s.codec).to_owned()
            };
            Combo::from_id_salt("codec")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for codec in [
                        CodecPreference::Auto,
                        CodecPreference::H264,
                        CodecPreference::Hevc,
                        CodecPreference::Av1,
                    ] {
                        ui.selectable_value(&mut s.codec, codec, codec_name(codec));
                    }
                    // Apple devices decode PyroWave on the processor where the GPU decoder cannot.
                    let menu_error = if tv
                        || cfg!(any(
                            target_os = "macos",
                            target_os = "ios",
                            target_os = "tvos"
                        )) {
                        None
                    } else {
                        gpu_probe(ui)
                    };
                    if pyrowave && menu_error.is_none() {
                        for codec in [CodecPreference::PyroWave, CodecPreference::PyroWave444] {
                            ui.selectable_value(&mut s.codec, codec, codec_name(codec));
                        }
                    }
                })
                .response
        },
    );
}

pub(super) fn draw_color_rows(ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>) {
    rows.requires(s.hdr, "hdr", en("HDR"), || {
        trf("Not used without {}", &[&tr("HDR")])
    });
    setting_row(
        ui,
        s,
        rows,
        &["hdr_format"],
        "HDR format",
        "Automatic picks the best HDR format both sides support. Switch to No Dolby Vision or HDR10 only if HDR colors look wrong.",
        |ui, s| {
            Combo::from_id_salt("hdr-format")
                .selected_text(hdr_format_name(s.hdr_format))
                .show_ui(ui, |ui| {
                    for choice in HdrFormatChoice::ALL {
                        // Only the Windows app asks for Dolby Vision.
                        if choice != HdrFormatChoice::NoDolbyVision || cfg!(windows) {
                            ui.selectable_value(&mut s.hdr_format, choice, hdr_format_name(choice));
                        }
                    }
                })
                .response
        },
    );
    rows.always();
    // PyroWave's 4:4:4 is a codec of its own.
    let pyrowave = super::tv::pyrowave_offered(rows.tv) && s.codec.is_pyrowave();
    rows.requires(!pyrowave, "codec", en("Video codec"), || {
        not_used_with(tr("PyroWave"))
    });
    setting_row(
        ui,
        s,
        rows,
        &["prefer_yuv444"],
        "4:4:4 full color",
        "Uses full 4:4:4 color detail so colored text and thin UI lines stay crisp. Needs more decoding power and PC support.",
        |ui, s| {
            let mut on = sharp_color(s);
            let response =
                widgets::choice(ui, "sharp-color", &mut on, [false, true], sharp_color_name);
            if on != sharp_color(s) {
                s.prefer_yuv444 = on;
            }
            response
        },
    );
    rows.requires(!s.hdr, "hdr", en("HDR"), || not_used_with(tr("HDR")));
    setting_row(
        ui,
        s,
        rows,
        &["sdr_10bit"],
        "10-bit SDR color",
        "Streams SDR video in 10-bit to reduce color banding in skies and gradients. Requires HEVC or AV1 and PC support.",
        |ui, s| toggle(ui, &mut s.sdr_10bit),
    );
    rows.always();
}
