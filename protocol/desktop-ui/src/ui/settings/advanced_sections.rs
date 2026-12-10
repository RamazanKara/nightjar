//! Settings rows for Advanced and Debug sections.

use super::*;

pub(super) fn draw_advanced_sections(
    ui: &mut Ui,
    commands: &mut Vec<Command>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let layered = ctx.layered;
    let links = &mut *ctx.links;
    let pace_pcs = ctx.pace_pcs;
    let test_pc = &mut *ctx.test_pc;
    let game_info_keys = &mut *ctx.game_info_keys;
    let mut open_page = ctx.open_page;
    let gpu_decoder_error = ctx.gpu_decoder_error.as_ref();
    rows.section(ui, en("Advanced"));
    // Windows PCs with two GPUs, for the whole app, not a PC or a profile.
    #[cfg(windows)]
    if let Some((power_saving_name, high_performance_name)) = (crate::platform_hooks::hooks().gpu_pair)().filter(|_| !layered) {
        setting_row(ui, s, rows, &["graphics_card"], "Graphics card", "Choose which GPU decodes and renders streams on dual-GPU Windows PCs. Automatic lets Windows decide.", |ui, s| {
            use crate::config::GraphicsCard;
            let name = |choice: GraphicsCard| match choice {
                GraphicsCard::Automatic => tr(choice.label()).to_owned(),
                GraphicsCard::PowerSaving => format!("{} ({})", tr(choice.label()), power_saving_name),
                GraphicsCard::HighPerformance => format!("{} ({})", tr(choice.label()), high_performance_name),
            };
            Combo::from_id_salt("graphics_card")
                .selected_text(name(s.graphics_card))
                .show_ui(ui, |ui| {
                    for choice in GraphicsCard::ALL {
                        ui.selectable_value(&mut s.graphics_card, choice, name(choice));
                    }
                })
                .response
        });
    }
    // Linux only (Windows draws with Direct3D 11), and for the whole app, not a PC or a profile.
    if cfg!(target_os = "linux") && !layered {
        setting_row(ui, s, rows, &["renderer"], "Renderer", "OpenGL cannot play HDR, upscaling, PyroWave, or 4:4:4 streams. Leave on Automatic to switch to Vulkan automatically when needed. Applies on next launch.", |ui, s| {
            Combo::from_id_salt("renderer")
                .selected_text(tr(s.renderer.label()))
                .show_ui(ui, |ui| {
                    for choice in crate::config::Renderer::ALL {
                        ui.selectable_value(&mut s.renderer, choice, tr(choice.label()));
                    }
                })
                .response
        });
    }
    // Linux only, for the whole app: a console or kiosk box draws straight to the display (`kms`).
    if cfg!(target_os = "linux") && !layered {
        setting_row(ui, s, rows, &["display_output"], "Display output", "Choose desktop window or direct display output (KMS) when no desktop session is running. Applies on next launch.", |ui, s| {
            Combo::from_id_salt("display_output")
                .selected_text(tr(s.display_output.label()))
                .show_ui(ui, |ui| {
                    for choice in crate::config::DisplayOutput::ALL {
                        ui.selectable_value(&mut s.display_output, choice, tr(choice.label()));
                    }
                })
                .response
        });
        rows.unused(s.vrr, || trf("Not used without {}", &[&tr("Variable refresh rate")]));
        setting_row(ui, s, rows, &["steamos_dock_vrr_recovery"], "BenQ GR10 dock VRR recovery", "On Steam Deck with a BenQ GR10 dock, resets the dock before streaming if a VRR display reports VRR unavailable. Briefly disconnects dock USB and Ethernet; enable only for VRR-capable displays.", |ui, s| {
            toggle(ui, &mut s.steamos_dock_vrr_recovery)
        });
    }
    // The player's own keys for SteamGridDB and IGDB, for the whole app: kept apart from the
    // settings (`crate::game_info`), taken in when a field is left.
    if !layered {
        rows.group(en("Artwork and game info"));
        let mut left = false;
        let mut key_field = |ui: &mut Ui, value: &mut String| {
            let response = ui
                .scope(|ui| {
                    ui.visuals_mut().widgets.inactive.bg_stroke =
                        Stroke::new(1.0, *OUTLINE_VARIANT);
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .desired_width(280.0)
                            .char_limit(200)
                            .font(regular(text::BODY))
                            .hint_text(tr("Not set")),
                    )
                })
                .inner;
            left |= response.lost_focus();
            response
        };
        rows.action("steamgriddb_key");
        setting_row(ui, s, rows, &[], "SteamGridDB API key", "Fetch missing cover art from SteamGridDB (sends game names). Leave empty to use only covers from your PC.", |ui, _| {
            key_field(ui, &mut game_info_keys.steamgriddb)
        });
        rows.action("igdb_client_id");
        setting_row(ui, s, rows, &[], "IGDB client ID", "Fetch genres, themes, and playtimes from IGDB using a Twitch developer app (sends game names).", |ui, _| {
            key_field(ui, &mut game_info_keys.igdb_client_id)
        });
        rows.action("igdb_client_secret");
        // Game facts need both: the secret does nothing until the client ID is set.
        rows.applies(!game_info_keys.igdb_client_id.trim().is_empty(), || trf("Not used without {}", &[&tr("IGDB client ID")]));
        rows.held = !game_info_keys.igdb_client_secret.trim().is_empty();
        setting_row(ui, s, rows, &[], "IGDB client secret", "Client secret paired with your IGDB client ID above.", |ui, _| {
            key_field(ui, &mut game_info_keys.igdb_client_secret)
        });
        if left {
            let trimmed = nightjar_policy::game_info::job::Keys {
                steamgriddb: game_info_keys.steamgriddb.trim().to_owned(),
                igdb_client_id: game_info_keys.igdb_client_id.trim().to_owned(),
                igdb_client_secret: game_info_keys.igdb_client_secret.trim().to_owned(),
            };
            commands.push(Command::SetGameInfoKeys(trimmed));
        }
    }
    rows.section(ui, en("Debug"));
    // Android's main rows first, in its order.
    setting_row(ui, s, rows, &["error_correction"], "Error correction (FEC)", "Extra recovery data sent to repair lost packets (shares your video bitrate). Try Automatic if the picture breaks up often.", |ui, s| {
        Combo::from_id_salt("error-correction")
            .selected_text(error_correction_name(s.error_correction))
            .show_ui(ui, |ui| {
                let fixed = ErrorCorrection::PERCENTAGES.map(ErrorCorrection::Percent);
                for mode in [ErrorCorrection::Host, ErrorCorrection::Auto].into_iter().chain(fixed) {
                    ui.selectable_value(&mut s.error_correction, mode, error_correction_name(mode));
                }
            }).response
    });
    rows.group(en("PyroWave"));
    if let Some(reason) = &gpu_decoder_error {
        rows.note(trf("GPU decoding isn’t available here: {}", &[reason]), *WARN);
    }
    setting_row(ui, s, rows, &["pyrowave_decoder"], "PyroWave decoder", if cfg!(target_os = "macos") { en("Choose CPU or GPU PyroWave decoding. On macOS, GPU requires Apple silicon and macOS 26+; leave on CPU unless CPU decoding cannot keep up.") } else { en("Choose GPU or CPU PyroWave decoding. GPU gives lower latency; switch to CPU if GPU decoding is unavailable.") }, |ui, s| {
        Combo::from_id_salt("pyrowave-decoder")
            .selected_text(tr(s.pyrowave_decoder.label()))
            .show_ui(ui, |ui| {
                for mode in [crate::config::PyroWaveDecoder::Cpu, crate::config::PyroWaveDecoder::Gpu] {
                    ui.selectable_value(&mut s.pyrowave_decoder, mode, tr(mode.label()));
                }
            })
            .response
    });
    rows.group(en("Decoder"));
    rows.when(!s.codec.is_pyrowave());
    setting_row(ui, s, rows, &["decoder"], "Video decoding", "Automatic uses hardware GPU decoding with automatic fallback. Software forces CPU decoding.", |ui, s| {
        Combo::from_id_salt("decoder")
            .selected_text(decoder_name(s.decoder))
            .show_ui(ui, |ui| {
                for decoder in [DecoderPreference::Auto, DecoderPreference::Software] {
                    ui.selectable_value(&mut s.decoder, decoder, decoder_name(decoder));
                }
            })
            .response
    });
    rows.always();
    rows.group("");
    // Automatic draws the PC's cursor here as well, and without it (or on TV) stays Captured.
    let mouse_mode = super::tv::effective_tv_mouse_mode(rows.tv, s.mouse_mode);
    if mouse_mode == MouseMode::Capture {
        unused_with(rows, mouse_name(mouse_mode));
    }
    setting_row(ui, s, rows, &["cursor_shapes"], "Local cursor", "Render the mouse cursor locally in Desktop pointer and Automatic modes for zero cursor lag.", |ui, s| {
        toggle(ui, &mut s.cursor_shapes)
    });
    rows.group(en("Diagnostics"));
    // Where a PC measures it, or a pace was saved; a PC's own page also has it.
    if let Some(pc) = network_test_pc(pace_pcs, *test_pc) {
        let pace = pc.record.pace.as_ref();
        if let Some(pace) = pace {
            rows.note(trf("{} Mbps · {}", &[&pace.pace_mbps, &if pace.qualified { tr("confirmed") } else { tr("best available") }]), *ON_SURFACE_VARIANT);
        }
        rows.action("pyrowave_pace");
        rows.room((if pace_pcs.len() > 1 { TEST_PC_W } else { 0.0 }) + (if pace.is_some() { 80.0 } else { 0.0 }));
        setting_row(ui, s, rows, &[], "PyroWave pace calibration", "Measures and saves the fastest safe PyroWave packet pace for your network (useful for USB Ethernet docks). Takes 1-3 minutes.", |ui, _| {
            let online = pc.reach == Reach::Online;
            let mut action = None;
            if online && pc.info.as_ref().is_some_and(|i| i.pyrowave_burst_probe) {
                let button = quiet_button(ui, "Calibrate");
                if button.clicked() { commands.push(Command::NetworkTest { host: pc.id, calibrate: true }); }
                action = Some(button);
            } else if !online {
                action = Some(offline(ui));
            }
            if pace.is_some() {
                let clear = text_button(ui, "Clear");
                if clear.clicked() { commands.push(Command::ClearPace(pc.id)); }
                action.get_or_insert(clear);
            }
            if pace_pcs.len() > 1 { test_pc_choice(ui, "pace-pc", pace_pcs, pc, test_pc); }
            action.unwrap_or_else(|| offline(ui))
        });
    }
    if !layered {
        rows.action("latency_benchmark");
        setting_row(ui, s, rows, &[], "Latency benchmark", "Benchmark this device's local video decode and display latency without connecting to a PC.", |ui, _| {
            let button = quiet_button(ui, "Open");
            if button.clicked() { open_page = Some(Screen::LatencyBenchmark); }
            links.push(("latency-benchmark-link", button.clone()));
            button
        });
        rows.action("export_latency_csv");
        setting_row(ui, s, rows, &[], "Export latency CSV", "Export the latest latency benchmark results as a CSV file.", |ui, _| {
            let button = quiet_button(ui, "Export");
            if button.clicked() { commands.push(Command::ExportLatencyCsv); }
            button
        });
    }
    ctx.open_page = open_page;
}
