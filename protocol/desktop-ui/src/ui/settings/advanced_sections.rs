//! Settings rows for Expert and Debug sections.

use super::*;

pub(super) fn draw_advanced_sections(
    ui: &mut Ui,
    commands: &mut Vec<Command>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let layered = ctx.layered;
    rows.section(ui, en("Expert"));
    super::video_sections::draw_codec_row(ui, s, rows, ctx);
    let local_tools = !layered && !rows.tv;
    let links = &mut *ctx.links;
    let pace_pcs = ctx.pace_pcs;
    let test_pc = &mut *ctx.test_pc;
    let game_info_keys = &mut *ctx.game_info_keys;
    let mut open_page = ctx.open_page;
    let gpu_decoder_error = ctx.gpu_decoder_error.as_ref();
    // Windows PCs with two GPUs, for the whole app, not a PC or a profile.
    #[cfg(windows)]
    if let Some((power_saving_name, high_performance_name)) =
        (crate::platform_hooks::hooks().gpu_pair)().filter(|_| local_tools)
    {
        setting_row(
            ui,
            s,
            rows,
            &["graphics_card"],
            "Graphics card",
            "Choose which GPU decodes and renders streams on dual-GPU Windows PCs. Automatic lets Windows decide.",
            |ui, s| {
                use crate::config::GraphicsCard;
                let name = |choice: GraphicsCard| match choice {
                    GraphicsCard::Automatic => tr(choice.label()).to_owned(),
                    GraphicsCard::PowerSaving => {
                        format!("{} ({})", tr(choice.label()), power_saving_name)
                    }
                    GraphicsCard::HighPerformance => {
                        format!("{} ({})", tr(choice.label()), high_performance_name)
                    }
                };
                widgets::choice(
                    ui,
                    "graphics_card",
                    &mut s.graphics_card,
                    GraphicsCard::ALL,
                    name,
                )
            },
        );
    }
    // Linux only (Windows draws with Direct3D 11), and for the whole app, not a PC or a profile.
    if cfg!(target_os = "linux") && local_tools {
        setting_row(
            ui,
            s,
            rows,
            &["renderer"],
            "Renderer",
            "OpenGL cannot play HDR, upscaling, PyroWave, or 4:4:4 streams. Leave on Automatic to switch to Vulkan automatically when needed. Applies once nothing is streaming.",
            |ui, s| {
                widgets::choice(
                    ui,
                    "renderer",
                    &mut s.renderer,
                    crate::config::Renderer::ALL,
                    |v| tr(v.label()),
                )
            },
        );
    }
    super::video_sections::draw_color_rows(ui, s, rows);
    setting_row(
        ui,
        s,
        rows,
        &["native_decoding"],
        "Native decoders",
        "Automatic picks the decoder that works best here (native VA-API on Linux with the OpenGL renderer after a check, otherwise FFmpeg). On tries native decoders without checking. If the picture stutters or looks wrong, choose Off for the next stream.",
        |ui, s| {
            widgets::choice(
                ui,
                "native_decoding",
                &mut s.native_decoding,
                crate::config::NativeDecoding::ALL,
                |v| tr(v.label()),
            )
        },
    );
    // Linux only, for the whole app: a console or kiosk box draws straight to the display (`kms`).
    if cfg!(target_os = "linux") && local_tools {
        setting_row(
            ui,
            s,
            rows,
            &["display_output"],
            "Display output",
            "Choose desktop window or direct display output (KMS) when no desktop session is running. Applies on next launch.",
            |ui, s| {
                widgets::choice(
                    ui,
                    "display_output",
                    &mut s.display_output,
                    crate::config::DisplayOutput::ALL,
                    |v| tr(v.label()),
                )
            },
        );
        if (crate::platform_hooks::hooks().amd_graphics)() {
            setting_row(
                ui,
                s,
                rows,
                &["amd_low_latency_decode"],
                "AMD low-latency decode",
                "Shortens AMD video decoding slightly, but uses more GPU power and drains battery faster. Automatic keeps it off on devices with a battery and on for desktops; applies on next launch.",
                |ui, s| {
                    widgets::choice(
                        ui,
                        "amd_low_latency_decode",
                        &mut s.amd_low_latency_decode,
                        crate::config::AmdLowLatencyDecode::ALL,
                        |v| tr(v.label()),
                    )
                },
            );
        }
        if (crate::platform_hooks::hooks().amd_stable_clocks)() {
            setting_row(
                ui,
                s,
                rows,
                &["amd_stable_clocks"],
                "AMD stable clocks",
                "Can shorten decode time of HEVC streams at 1440p or 4K and 60 fps, but uses more power. Applies from the next stream.",
                |ui, s| toggle(ui, &mut s.amd_stable_clocks),
            );
        }
    }
    // Only list a provider the player asked for or already uses. Keep even the last
    // cleared field until it loses focus, so removing an account is saved too.
    if local_tools {
        let art = Id::unique("game info artwork key");
        let id = Id::unique("game info client id");
        let secret = Id::unique("game info client secret");
        let in_use = |key| ui.memory(|m| m.has_focus(key) || m.had_focus_last_frame(key));
        let keep_art = game_info_keys.art() || in_use(art);
        let keep_id = !game_info_keys.igdb_client_id.trim().is_empty() || in_use(id);
        let keep_secret = !game_info_keys.igdb_client_secret.trim().is_empty() || in_use(secret);
        let show_art = ctx.show_steamgriddb || keep_art;
        let show_info = ctx.show_igdb || keep_id || keep_secret;
        if show_art || show_info {
            rows.group(en("Artwork and game info"));
        }
        let mut save = false;
        let mut key_field = |ui: &mut Ui, field: Id, value: &mut String, secret: bool| {
            let response = ui
                .scope(|ui| {
                    ui.visuals_mut().widgets.inactive.bg_stroke =
                        Stroke::new(1.0, *OUTLINE_VARIANT);
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .id(field)
                            .password(secret)
                            .desired_width(ui.available_width().min(280.0))
                            .char_limit(200)
                            .font(regular(text::BODY))
                            .hint_text(tr("Not set")),
                    )
                })
                .inner;
            // Clearing a key is an opt-out even if the row disappears on Back.
            save |= response.lost_focus() || (response.changed() && value.trim().is_empty());
            response
        };
        if show_art {
            rows.action("steamgriddb_key");
            rows.held = keep_art;
            setting_row(
                ui,
                s,
                rows,
                &[],
                "SteamGridDB API key",
                "Fetch missing cover art from SteamGridDB (sends game names). Leave empty to use only covers from your PC.",
                |ui, _| {
                    let field = key_field(ui, art, &mut game_info_keys.steamgriddb, true);
                    links.push((COVER_KEY_LINK, field.clone()));
                    field
                },
            );
        }
        if show_info {
            rows.action("igdb_client_id");
            rows.held = keep_id;
            setting_row(
                ui,
                s,
                rows,
                &[],
                "IGDB client ID",
                "Fetch genres, themes, and playtimes from IGDB using a Twitch developer app (sends game names).",
                |ui, _| key_field(ui, id, &mut game_info_keys.igdb_client_id, false),
            );
            rows.action("igdb_client_secret");
            // Game facts need both: the secret does nothing until the client ID is set.
            rows.applies(!game_info_keys.igdb_client_id.trim().is_empty(), || {
                trf("Not used without {}", &[&tr("IGDB client ID")])
            });
            rows.held = keep_secret;
            setting_row(
                ui,
                s,
                rows,
                &[],
                "IGDB client secret",
                "Client secret paired with your IGDB client ID above.",
                |ui, _| key_field(ui, secret, &mut game_info_keys.igdb_client_secret, true),
            );
        }
        if save {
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
    setting_row(
        ui,
        s,
        rows,
        &["error_correction"],
        "Error correction (FEC)",
        "Extra recovery data sent to repair lost packets (shares your video bitrate). Try Automatic if the picture breaks up often.",
        |ui, s| {
            Combo::from_id_salt("error-correction")
                .selected_text(error_correction_name(s.error_correction))
                .show_ui(ui, |ui| {
                    let fixed = ErrorCorrection::PERCENTAGES.map(ErrorCorrection::Percent);
                    for mode in [ErrorCorrection::Host, ErrorCorrection::Auto]
                        .into_iter()
                        .chain(fixed)
                    {
                        ui.selectable_value(
                            &mut s.error_correction,
                            mode,
                            error_correction_name(mode),
                        );
                    }
                })
                .response
        },
    );
    rows.group(en("PyroWave"));
    if let Some(reason) = &gpu_decoder_error {
        rows.note(
            trf("GPU decoding isn’t available here: {}", &[reason]),
            *WARN,
        );
    }
    let decoder_help = if cfg!(target_os = "macos")
        && option_env!("NIGHTJAR_PYROWAVE_METAL") != Some("1")
    {
        en(
            "Choose CPU or GPU PyroWave decoding. On macOS, GPU requires Apple silicon and macOS 26+; leave on CPU unless CPU decoding cannot keep up.",
        )
    } else {
        en(
            "Choose GPU or CPU PyroWave decoding. GPU gives lower latency; switch to CPU if GPU decoding is unavailable.",
        )
    };
    rows.requires(s.codec.is_pyrowave(), "codec", en("Video codec"), || {
        trf("Not used without {}", &[&tr("PyroWave")])
    });
    setting_row(
        ui,
        s,
        rows,
        &["pyrowave_decoder"],
        "PyroWave decoder",
        decoder_help,
        |ui, s| {
            widgets::choice(
                ui,
                "pyrowave-decoder",
                &mut s.pyrowave_decoder,
                [
                    crate::config::PyroWaveDecoder::Cpu,
                    crate::config::PyroWaveDecoder::Gpu,
                ],
                |v| tr(v.label()),
            )
        },
    );
    rows.group(en("Decoder"));
    rows.requires(!s.codec.is_pyrowave(), "codec", en("Video codec"), || {
        not_used_with(tr("PyroWave"))
    });
    setting_row(
        ui,
        s,
        rows,
        &["decoder"],
        "Video decoding",
        "Automatic uses hardware GPU decoding with automatic fallback. Software forces CPU decoding.",
        |ui, s| {
            widgets::choice(
                ui,
                "decoder",
                &mut s.decoder,
                [DecoderPreference::Auto, DecoderPreference::Software],
                decoder_name,
            )
        },
    );
    rows.always();
    rows.group(en("Diagnostics"));
    // Where a PC measures it, or a pace was saved; a PC's own page also has it.
    if let Some(pc) = network_test_pc(pace_pcs, *test_pc) {
        let pace = pc.record.pace.as_ref();
        if let Some(pace) = pace {
            rows.note(
                trf(
                    "{} Mbps · {}",
                    &[
                        &pace.pace_mbps,
                        &if pace.qualified {
                            tr("confirmed")
                        } else {
                            tr("best available")
                        },
                    ],
                ),
                *ON_SURFACE_VARIANT,
            );
        }
        rows.action("pyrowave_pace");
        rows.room(
            (if pace_pcs.len() > 1 { TEST_PC_W } else { 0.0 })
                + (if pace.is_some() { 80.0 } else { 0.0 }),
        );
        setting_row(
            ui,
            s,
            rows,
            &[],
            "PyroWave pace calibration",
            "Measures and saves the fastest safe PyroWave packet pace for your network (useful for USB Ethernet docks). Takes 1-3 minutes.",
            |ui, _| {
                let online = pc.reach == Reach::Online;
                let mut action = None;
                if online && pc.info.as_ref().is_some_and(|i| i.pyrowave_burst_probe) {
                    let button = quiet_button(ui, "Calibrate");
                    if button.clicked() {
                        commands.push(Command::NetworkTest {
                            host: pc.id,
                            calibrate: true,
                        });
                    }
                    links.push((PACE_TEST_LINK, button.clone()));
                    action = Some(button);
                } else if !online {
                    action = Some(offline(ui));
                }
                if pace.is_some() {
                    let clear = text_button(ui, "Clear");
                    if clear.clicked() {
                        commands.push(Command::ClearPace(pc.id));
                    }
                    action.get_or_insert(clear);
                }
                if pace_pcs.len() > 1 {
                    test_pc_choice(ui, "pace-pc", pace_pcs, pc, test_pc);
                }
                action.unwrap_or_else(|| offline(ui))
            },
        );
    }
    if !layered {
        rows.action("latency_benchmark");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Latency benchmark",
            "Benchmark this device's local video decode and display latency without connecting to a PC.",
            |ui, _| {
                let button = quiet_button(ui, "Open");
                if button.clicked() {
                    open_page = Some(Screen::LatencyBenchmark);
                }
                links.push(("latency-benchmark-link", button.clone()));
                button
            },
        );
        rows.action("export_latency_csv");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Export latency CSV",
            "Save the last stream’s timings as a CSV file.",
            |ui, _| {
                let button = quiet_button(ui, "Export");
                if button.clicked() {
                    commands.push(Command::ExportLatencyCsv);
                }
                button
            },
        );
    }
    ctx.open_page = open_page;
    if let Some(section) = row::parent_jump(ui, rows.layer_id) {
        ctx.jump_section = Some((section, None));
    }
}
