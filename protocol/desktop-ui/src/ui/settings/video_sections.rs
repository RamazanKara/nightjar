//! Settings rows for Recommended, Video, and Display & image sections.

use super::*;
use nightjar_policy::video_codec::hdr::HdrFormatChoice;

pub(super) fn draw_video_sections(
    ui: &mut Ui,
    view: &View<'_>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let display = ctx.display;
    let wayland = ctx.wayland;
    let open = ctx.open;
    let vrr_offered = ctx.vrr_offered;
    let vrr_capable = ctx.vrr_capable;
    let mobile_shown = ctx.mobile_shown;
    let mut mobile_limit = ctx.mobile_limit;
    let custom_size_on = &mut *ctx.custom_size_on;
    let custom_fps_on = &mut *ctx.custom_fps_on;
    let probe_device = ctx.probe_device;
    let (gpu_mode, ten_bit, auto_renderer) = (ctx.gpu_mode, ctx.ten_bit, ctx.auto_renderer);
    let gpu_probe =
        move |ui: &Ui| run_gpu_probe(ui, probe_device, gpu_mode, ten_bit, auto_renderer);
    let screen = ctx.screen;
    if !ctx.layered && (open == en("Recommended") || rows.searching()) {
        rows.section(ui, en("Recommended"));
        if !ctx.hdr_probed {
            if let Some(probe) = ctx.hdr_display_probe {
                ctx.hdr_display = probe();
            }
            ctx.hdr_probed = true;
        }
        let caps = simple_caps(&display, ctx.hdr_display, vrr_capable);
        let windowed = crate::platform_hooks::hooks().windowed_stream(s.window_mode);
        // Stream smoothness (with contextual Pacing diagram on deliberate interaction)
        let (mut choices, _) = simple_state(s, &display, &caps, vrr_capable);
        let smoothness_custom =
            simple_row_custom(s, &display, &caps, vrr_capable, SimpleRow::Smoothness);
        let mut smoothness = choices.smoothness;
        let smoothness_text = if smoothness_custom {
            tr("Custom")
        } else {
            tr(simple_smoothness_name(smoothness))
        };
        let pacing_pic = settings_previews::recommended_pacing_picture(s, vrr_capable, windowed);
        rows.preview_with(Preview::FramePacing, pacing_pic, smoothness_text);
        rows.custom_reset(
            simple_smoothness_name(simple::Smoothness::Auto),
            smoothness_custom || smoothness != simple::Smoothness::Auto,
        );
        rows.defer_reset();
        setting_row(
            ui,
            s,
            rows,
            &["simple_smoothness"],
            "Stream smoothness",
            "Auto uses VRR when available or tear-free V-Sync. Balanced paces to the stream’s rate with the newest frame. Smoothest prioritizes even motion with extra delay; Low delay turns V-Sync and VRR off to show frames immediately.",
            |ui, s| {
                let mut picked = None;
                let response = Combo::from_id_salt("simple-smoothness")
                    .selected_text(smoothness_text)
                    .show_ui(ui, |ui| {
                        for each in simple::Smoothness::ALL {
                            if ui
                                .selectable_value(
                                    &mut smoothness,
                                    each,
                                    tr(simple_smoothness_name(each)),
                                )
                                .clicked()
                            {
                                picked = Some(each);
                            }
                        }
                    })
                    .response;
                if let Some(value) = picked {
                    choices.smoothness = value;
                    simple_apply_row(s, &display, &caps, choices, SimpleRow::Smoothness);
                }
                response
            },
        );
        if rows.take_reset() {
            choices.smoothness = simple::Smoothness::Auto;
            simple_apply_row(s, &display, &caps, choices, SimpleRow::Smoothness);
        }
        // Picture quality
        let (mut choices, _) = simple_state(s, &display, &caps, vrr_capable);
        let picture_custom = simple_row_custom(s, &display, &caps, vrr_capable, SimpleRow::Picture);
        let mut picture = choices.picture;
        let picture_text = if picture_custom {
            tr("Custom")
        } else {
            tr(simple_picture_name(picture))
        };
        rows.custom_reset(
            simple_picture_name(simple::Picture::Auto),
            picture_custom || picture != simple::Picture::Auto,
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
                let mut picked = None;
                let response = Combo::from_id_salt("simple-picture")
                    .selected_text(picture_text)
                    .show_ui(ui, |ui| {
                        for each in simple::Picture::ALL {
                            if ui
                                .selectable_value(&mut picture, each, tr(simple_picture_name(each)))
                                .clicked()
                            {
                                picked = Some(each);
                            }
                        }
                    })
                    .response;
                if let Some(value) = picked {
                    choices.picture = value;
                    simple_apply_row(s, &display, &caps, choices, SimpleRow::Picture);
                }
                response
            },
        );
        if rows.take_reset() {
            choices.picture = simple::Picture::Auto;
            simple_apply_row(s, &display, &caps, choices, SimpleRow::Picture);
        }
        // The screen the simple layer streams at: shows native mode and offers a direct jump to Video.
        rows.action("simple_screen");
        let mut jump_video = false;
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Screen",
            "Uses this display's native resolution and refresh rate. Lower them in Video if the stream stutters.",
            |ui, _| {
                let button = button(ui, None, tr("Details"), Tone::Quiet, Size::COMPACT);
                jump_video = button.clicked();
                ui.label(
                    RichText::new(trf(
                        "{0}×{1} at {2} Hz",
                        &[
                            &display.width,
                            &display.height,
                            &(display.refresh_hz.round() as u32),
                        ],
                    ))
                    .color(*ON_SURFACE_VARIANT),
                );
                button
            },
        );
        if jump_video {
            ctx.jump_section = Some(en("Video"));
        }
        // HDR (with contextual HDR tone ramp on deliberate interaction)
        let (mut choices, _) = simple_state(s, &display, &caps, vrr_capable);
        let hdr_custom = simple_row_custom(s, &display, &caps, vrr_capable, SimpleRow::Hdr);
        let mut hdr = choices.hdr;
        let hdr_text = if hdr_custom {
            tr("Custom")
        } else {
            tr(simple_hdr_name(hdr))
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
                let mut picked = None;
                let response = Combo::from_id_salt("simple-hdr")
                    .selected_text(hdr_text)
                    .show_ui(ui, |ui| {
                        for each in simple::Hdr::ALL {
                            if ui
                                .selectable_value(&mut hdr, each, tr(simple_hdr_name(each)))
                                .clicked()
                            {
                                picked = Some(each);
                            }
                        }
                    })
                    .response;
                if let Some(value) = picked {
                    choices.hdr = value;
                    simple_apply_row(s, &display, &caps, choices, SimpleRow::Hdr);
                }
                response
            },
        );
        if rows.take_reset() {
            choices.hdr = simple::Hdr::Off;
            simple_apply_row(s, &display, &caps, choices, SimpleRow::Hdr);
        }
        // Console mode: the existing Home start screen, not a second launcher.
        rows.action("simple_console");
        let mut console = start_screen(s) == StartScreen::Home;
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Console mode",
            "Opens directly into a full-screen game launcher designed for controllers and remotes. Turn off to start on the PC list instead.",
            |ui, s| {
                let response = toggle(ui, &mut console);
                if response.changed() {
                    set_start_screen(
                        s,
                        if console {
                            StartScreen::Home
                        } else {
                            StartScreen::Pcs
                        },
                    );
                }
                response
            },
        );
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
    let native = trf("Native ({}x{})", &[&display.width, &display.height]);
    let scaled_label = |pct: u32| {
        let (w, h) = crate::stream_types::scaled_native_resolution(display, pct);
        trf("Native {}% ({}x{})", &[&pct, &w, &h])
    };
    let is_native = s.width == 0 || s.height == 0;
    // iPhone Duo has one more size, named after the phone.
    let duo_size = safe_area::duo(ui.ctx()).map(|_| DUO_RESOLUTION);
    let offered = |size: (u32, u32)| RESOLUTIONS.contains(&size) || duo_size == Some(size);
    let duo_label = |(w, h): (u32, u32)| format!("iPhone Duo ({w}x{h})");
    let custom_size =
        !is_native && (*custom_size_on == Some(screen) || !offered((s.width, s.height)));
    let current = if is_native {
        if native_scale == 100 {
            native.clone()
        } else {
            scaled_label(native_scale)
        }
    } else if custom_size {
        trf("Custom ({}x{})", &[&s.width, &s.height])
    } else if duo_size == Some((s.width, s.height)) {
        duo_label((s.width, s.height))
    } else {
        format!("{}x{}", s.width, s.height)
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
                                format!("{w}x{h}"),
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
                    step_value(ui, &mut s.width, 320..=7680, 16.0, |d| d);
                    ui.label("×");
                    step_value(ui, &mut s.height, 240..=4320, 16.0, |d| d);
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
        "Stream frame rate (FPS). Higher looks smoother but needs more bandwidth and decoding power.",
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
    let (w, h, fps, bitrate) = stream_mode(s, display);
    let recommended = stream_mode_default_bitrate(s, display);
    let mut automatic = s.bitrate_kbps == 0;
    setting_row(
        ui,
        s,
        rows,
        &["bitrate_kbps"],
        "Automatic bitrate",
        "Automatically picks a bitrate matching your resolution, frame rate, and codec. On mobile data or another metered network it uses a quarter of that, but at least 5 Mbps. Turn off to set a custom bitrate.",
        |ui, s| {
            let r = toggle(ui, &mut automatic);
            if r.changed() {
                s.bitrate_kbps = if automatic { 0 } else { recommended };
            }
            r
        },
    );
    if !automatic {
        let codec_max = nightjar_policy::bitrate::max_bitrate_kbps(s.codec.is_pyrowave());
        let max_mbps = crate::stream_overlay_widgets::slider_ceiling(ui.ctx(), codec_max, bitrate)
            as f32
            / 1000.0;
        let mut mbps = bitrate as f32 / 1000.0;
        // A chosen bitrate below PyroWave's minimum stays; the row says what it costs.
        if let Some(warning) = pyrowave_bitrate_warning(s, w, h, fps) {
            rows.note(warning, *WARN);
        }
        setting_row(
            ui,
            s,
            rows,
            &["bitrate_kbps"],
            "Bitrate",
            "Video bandwidth per second. Higher looks sharper; lower it if the stream stutters or drops frames.",
            |ui, s| {
                let r = log_slider(
                    ui,
                    &mut mbps,
                    0.5..=max_mbps,
                    0.5,
                    mbps_text,
                    |rail| rail.logarithmic(true).step_by(0.5),
                    |field| field.suffix(" Mbps").max_decimals(1).speed(0.5),
                );
                if r.changed() {
                    s.bitrate_kbps = (mbps * 1000.0).round() as u32;
                }
                r
            },
        );
    }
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
    if rows.ios {
        rows.when(s.hdr);
        setting_row(
            ui,
            s,
            rows,
            &["hdr_max_brightness"],
            "Max brightness in HDR",
            "Temporarily raises display brightness during HDR streams for peak highlights and restores it afterward.",
            |ui, s| toggle(ui, &mut s.hdr_max_brightness),
        );
        rows.always();
    }
    setting_row(
        ui,
        s,
        rows,
        &["lower_bitrate"],
        "Adaptive bitrate",
        "Off (fixed bitrate) can freeze on weak networks. PC default lowers bitrate on packet loss; Aggressive lowers it earlier to prevent stutter.",
        |ui, s| {
            let current = s.lower_bitrate;
            Combo::from_id_salt("lower-bitrate")
                .selected_text(tr(lower_bitrate_name(current)))
                .show_ui(ui, |ui| {
                    for each in LowerBitrate::ALL {
                        ui.selectable_value(
                            &mut s.lower_bitrate,
                            each,
                            tr(lower_bitrate_name(each)),
                        );
                    }
                })
                .response
        },
    );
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
    rows.when(s.hdr);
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
    // PyroWave's 4:4:4 is a codec of its own.
    rows.when(!s.codec.is_pyrowave());
    setting_row(
        ui,
        s,
        rows,
        &["prefer_yuv444"],
        "4:4:4 full color",
        "Uses full 4:4:4 color detail so colored text and thin UI lines stay crisp. Needs more decoding power and PC support.",
        |ui, s| {
            let mut on = sharp_color(s);
            let response = Combo::from_id_salt("sharp-color")
                .selected_text(sharp_color_name(on))
                .show_ui(ui, |ui| {
                    for choice in [false, true] {
                        ui.selectable_value(&mut on, choice, sharp_color_name(choice));
                    }
                })
                .response;
            if on != sharp_color(s) {
                s.prefer_yuv444 = on;
            }
            response
        },
    );
    rows.when(!s.hdr && !s.codec.is_pyrowave());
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
    setting_row(
        ui,
        s,
        rows,
        &["native_decoders"],
        "Native decoders",
        "Uses the built-in hardware decoders instead of FFmpeg where available, and falls back to FFmpeg automatically when a stream cannot use it. Turn this off if playback glitches on your GPU; the change applies from the next stream.",
        |ui, s| toggle(ui, &mut s.native_decoders),
    );
    setting_row(
        ui,
        s,
        rows,
        &["frame_warp"],
        "Frame Warp",
        "Shifts the latest frame during mouse or right-stick camera turns for instant visual response. Requires PC support.",
        |ui, s| toggle(ui, &mut s.frame_warp),
    );
    setting_row(
        ui,
        s,
        rows,
        &["motion_cover"],
        "Smooth over lost frames",
        "When frames are lost, the last one keeps moving with the camera instead of freezing. Characters hold their pose and the edges may blur. Requires PC support.",
        |ui, s| toggle(ui, &mut s.motion_cover),
    );
    setting_row(
        ui,
        s,
        rows,
        &["frame_generation"],
        "Frame generation on this device",
        "Fills the screen’s spare refreshes with predicted frames, so 60 fps moves more smoothly on a 120 Hz screen, without added delay. Fast scenes may show small errors, and it uses more graphics power and battery. Automatic picks the fastest way to find the motion. Not used with Low latency.",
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
        "Automatically lowers resolution or FPS if the network or device struggles, then restores it when stable. Requires PC support.",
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
            Combo::from_id_salt("quality-min-size")
                .selected_text(short_edge_name(s.quality_min_short_edge))
                .show_ui(ui, |ui| {
                    for edge in nightjar_policy::quality::MIN_SHORT_EDGE_CHOICES {
                        ui.selectable_value(
                            &mut s.quality_min_short_edge,
                            edge,
                            short_edge_name(edge),
                        );
                    }
                })
                .response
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
            Combo::from_id_salt("quality-min-fps")
                .selected_text(trf("{} fps", &[&s.quality_min_fps]))
                .show_ui(ui, |ui| {
                    for fps in nightjar_policy::quality::MIN_FPS_CHOICES {
                        ui.selectable_value(&mut s.quality_min_fps, fps, trf("{} fps", &[&fps]));
                    }
                })
                .response
        },
    );
    rows.always();
    // Only a Wayland desktop's HDR description has the choice; Windows maps HDR itself.
    if cfg!(target_os = "linux") {
        rows.when(s.hdr && wayland);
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
            Combo::from_id_salt("window")
                .selected_text(window_name(s.window_mode))
                .show_ui(ui, |ui| {
                    for &mode in modes {
                        ui.selectable_value(&mut s.window_mode, mode, window_name(mode));
                    }
                })
                .response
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
            Combo::from_id_salt("video-scaling")
                .selected_text(tr(s.video_scaling.label()))
                .show_ui(ui, |ui| {
                    for mode in [
                        VideoScaling::Fit,
                        VideoScaling::Fill,
                        VideoScaling::Stretch,
                        VideoScaling::Native,
                    ] {
                        ui.selectable_value(&mut s.video_scaling, mode, tr(mode.label()));
                    }
                })
                .response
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
    let windowed = crate::platform_hooks::hooks().windowed_stream(s.window_mode);
    let windowed_vrr_fallback = s.vrr && vrr_capable && windowed;
    rows.when(vrr_offered);
    if windowed_vrr_fallback {
        rows.note(
            tr("In Windowed mode, Variable refresh rate falls back to your V-Sync setting.")
                .to_owned(),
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
                let response = Combo::from_id_salt("vrr")
                    .selected_text(vrr_choice_name(current))
                    .show_ui(ui, |ui| {
                        for each in VrrChoice::OFFERED {
                            ui.selectable_value(&mut choice, each, vrr_choice_name(each));
                        }
                    })
                    .response;
                if choice != current {
                    set_vrr_choice(s, choice);
                }
                response
            } else {
                toggle(ui, &mut s.vrr)
            }
        },
    );
    rows.always();
    let vrr = s.vrr && vrr_capable;
    let vrr_active = vrr && !windowed;
    rows.when(!vrr_active);
    if !vrr_active && !s.vsync && s.frame_pacing.forces_vsync() {
        rows.note(
            trf("Not used without {}", &[&tr("V-Sync")]),
            *ON_SURFACE_VARIANT,
        );
    }
    // A main row beside Variable refresh rate, as on Android.
    rows.preview(Preview::FramePacing);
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
            let mut picked = before.offered();
            let response = Combo::from_id_salt("frame-pacing")
                .selected_text(tr(s.frame_pacing.label()))
                .show_ui(ui, |ui| {
                    for &each in FramePacing::ALL {
                        ui.selectable_value(&mut picked, each, tr(each.label()));
                    }
                })
                .response;
            if picked != before.offered() {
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
        "Holds each frame evenly on fixed-refresh displays running at 2x-4x stream FPS (such as 60 FPS on 120 Hz) to reduce stutter for slight extra delay. Has no effect or delay on 1:1, non-multiple, or VRR displays.",
        |ui, s| toggle(ui, &mut s.fractional_vsync),
    );
    if s.vsync {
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
        "Reports display refresh timing to a compatible PC so frames arrive right before scanout, lowering latency and stutter. Leave on unless display refresh timing is unstable.",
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
    rows.when(matches!(
        s.video_scaling,
        crate::config::VideoScaling::Fit | crate::config::VideoScaling::Native
    ));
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
            let response = Combo::from_id_salt("video-position")
                .selected_text(video_position_name(s.align_video_top))
                .show_ui(ui, |ui| {
                    for top in [false, true] {
                        ui.selectable_value(&mut s.align_video_top, top, video_position_name(top));
                    }
                })
                .response;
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
    rows.when(display_choice(s, modes).1);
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
            Combo::from_id_salt("virtual-display-dpi")
                .selected_text(display_scale_name(s.virtual_display_dpi))
                .show_ui(ui, |ui| {
                    for percent in crate::config::DISPLAY_SCALES {
                        ui.selectable_value(
                            &mut s.virtual_display_dpi,
                            percent,
                            display_scale_name(percent),
                        );
                    }
                })
                .response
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

/// The codec a TV shows for a PyroWave chosen on another device: the Automatic it streams with.
pub(super) fn tv_codec_name(codec: CodecPreference) -> String {
    debug_assert!(codec.is_pyrowave());
    format!(
        "{} ({})",
        codec_name(CodecPreference::Auto),
        tr("PyroWave isn’t available on a TV")
    )
}
