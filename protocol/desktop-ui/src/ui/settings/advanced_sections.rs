//! Settings rows for Advanced and Debug sections.

use super::*;

/// Safe MCP client configuration JSON copied by the 1-click setup card in Settings → Advanced.
/// Never includes `--dev`, tokens, or secrets.
pub const MCP_CLIENT_CONFIG_JSON: &str =
    r#"{"mcpServers":{"rubylight":{"command":"rubylight-mcp","args":["--target","auto"]}}}"#;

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
    if let Some((power_saving_name, high_performance_name)) =
        (crate::platform_hooks::hooks().gpu_pair)().filter(|_| !layered)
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
                Combo::from_id_salt("graphics_card")
                    .selected_text(name(s.graphics_card))
                    .show_ui(ui, |ui| {
                        for choice in GraphicsCard::ALL {
                            ui.selectable_value(&mut s.graphics_card, choice, name(choice));
                        }
                    })
                    .response
            },
        );
    }
    // Linux only (Windows draws with Direct3D 11), and for the whole app, not a PC or a profile.
    if cfg!(target_os = "linux") && !layered {
        setting_row(
            ui,
            s,
            rows,
            &["renderer"],
            "Renderer",
            "OpenGL cannot play HDR, upscaling, PyroWave, or 4:4:4 streams. Leave on Automatic to switch to Vulkan automatically when needed. Applies once nothing is streaming.",
            |ui, s| {
                Combo::from_id_salt("renderer")
                    .selected_text(tr(s.renderer.label()))
                    .show_ui(ui, |ui| {
                        for choice in crate::config::Renderer::ALL {
                            ui.selectable_value(&mut s.renderer, choice, tr(choice.label()));
                        }
                    })
                    .response
            },
        );
    }
    // Linux only, for the whole app: a console or kiosk box draws straight to the display (`kms`).
    if cfg!(target_os = "linux") && !layered {
        setting_row(
            ui,
            s,
            rows,
            &["display_output"],
            "Display output",
            "Choose desktop window or direct display output (KMS) when no desktop session is running. Applies on next launch.",
            |ui, s| {
                Combo::from_id_salt("display_output")
                    .selected_text(tr(s.display_output.label()))
                    .show_ui(ui, |ui| {
                        for choice in crate::config::DisplayOutput::ALL {
                            ui.selectable_value(&mut s.display_output, choice, tr(choice.label()));
                        }
                    })
                    .response
            },
        );
        // A PC, game or profile can turn VRR on, and its page doesn't have this row.
        rows.unused(s.vrr, || {
            trf("Not used without {}", &[&tr("Variable refresh rate")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["steamos_dock_vrr_recovery"],
            "BenQ GR10 dock VRR recovery",
            "On Steam Deck with a BenQ GR10 dock, resets the dock before streaming if a VRR display reports VRR unavailable. Briefly disconnects dock USB and Ethernet; enable only for VRR-capable displays.",
            |ui, s| toggle(ui, &mut s.steamos_dock_vrr_recovery),
        );
    }
    // Desktop-only MCP computer-use safety controls, disabled by default and never overridable
    // per PC, game, or profile.
    if !layered {
        rows.group(en("AI troubleshooting"));
        setting_row(
            ui,
            s,
            rows,
            &["mcp_troubleshooting_enabled"],
            en("Let an AI assistant find stream problems"),
            en(
                "An assistant on this device may ask to read stream measurements, settings, and the log, with the names and addresses Nightjar knows removed. You allow each access for one hour, and settings change only when you apply a suggestion. Off by default.",
            ),
            |ui, s| toggle(ui, &mut s.mcp_troubleshooting_enabled),
        );
        let drew_assist_toggle = rows
            .drawn
            .iter()
            .any(|(key, _)| *key == "mcp_troubleshooting_enabled");
        if s.mcp_troubleshooting_enabled && drew_assist_toggle {
            super::assist_card::draw(ui, ctx.assist, ctx.mcp_bridge_status, commands);
        }
        rows.group(en("MCP Computer Use"));
        if s.mcp_computer_use_enabled {
            rows.note(
                tr("Local AI agents can view frames and send input while enabled. Press Ctrl+Alt+Esc to stop immediately.").to_owned(),
                *WARN,
            );
        }
        let drew_mcp_toggle = setting_row(
            ui,
            s,
            rows,
            &["mcp_computer_use_enabled"],
            en("Enable MCP computer use"),
            en(
                "Allow a local MCP client to capture stream frames and send input to this session. Off by default; turn on only while actively supervising an agent.",
            ),
            |ui, s| toggle(ui, &mut s.mcp_computer_use_enabled),
        )
        .is_some();
        let mcp_on = s.mcp_computer_use_enabled;
        if mcp_on && drew_mcp_toggle {
            draw_mcp_setup_card(ui, ctx.mcp_bridge_status, &mut ctx.toast, commands);
        }
        rows.applies(mcp_on, || {
            trf("Not used without {}", &[&tr("Enable MCP computer use")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["mcp_require_session_approval"],
            en("Require session approval"),
            en(
                "Ask for explicit approval before an MCP agent can send input to a session. Leave on unless running in a dedicated isolated sandbox.",
            ),
            |ui, s| toggle(ui, &mut s.mcp_require_session_approval),
        );
        rows.applies(mcp_on, || {
            trf("Not used without {}", &[&tr("Enable MCP computer use")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["mcp_human_takeover_cooldown_ms"],
            en("Human takeover cooldown"),
            en(
                "Pause agent input after you move the mouse or press a key (500 to 60000 ms). Higher values give you more time before control can resume.",
            ),
            |ui, s| {
                slider(
                    ui,
                    &mut s.mcp_human_takeover_cooldown_ms,
                    500..=60_000,
                    500.0,
                    |v| format!("{v} ms"),
                    |rail| rail,
                    |field| field.suffix(" ms"),
                )
            },
        );
        rows.applies(mcp_on, || {
            trf("Not used without {}", &[&tr("Enable MCP computer use")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["mcp_max_actions_per_sec"],
            en("Max agent actions per second"),
            en(
                "Cap how many mouse or keyboard actions an MCP agent can send each second (1 to 60). Lower values make runaway scripts easier to interrupt.",
            ),
            |ui, s| {
                slider(
                    ui,
                    &mut s.mcp_max_actions_per_sec,
                    1..=60,
                    1.0,
                    |v| format!("{v}/s"),
                    |rail| rail,
                    |field| field.suffix("/s"),
                )
            },
        );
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
        setting_row(
            ui,
            s,
            rows,
            &[],
            "SteamGridDB API key",
            "Fetch missing cover art from SteamGridDB (sends game names). Leave empty to use only covers from your PC.",
            |ui, _| {
                let field = key_field(ui, &mut game_info_keys.steamgriddb);
                links.push((COVER_KEY_LINK, field.clone()));
                field
            },
        );
        rows.action("igdb_client_id");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "IGDB client ID",
            "Fetch genres, themes, and playtimes from IGDB using a Twitch developer app (sends game names).",
            |ui, _| key_field(ui, &mut game_info_keys.igdb_client_id),
        );
        rows.action("igdb_client_secret");
        // Game facts need both: the secret does nothing until the client ID is set.
        rows.applies(!game_info_keys.igdb_client_id.trim().is_empty(), || {
            trf("Not used without {}", &[&tr("IGDB client ID")])
        });
        rows.held = !game_info_keys.igdb_client_secret.trim().is_empty();
        setting_row(
            ui,
            s,
            rows,
            &[],
            "IGDB client secret",
            "Client secret paired with your IGDB client ID above.",
            |ui, _| key_field(ui, &mut game_info_keys.igdb_client_secret),
        );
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
    rows.applies(s.codec.is_pyrowave(), || {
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
            Combo::from_id_salt("pyrowave-decoder")
                .selected_text(tr(s.pyrowave_decoder.label()))
                .show_ui(ui, |ui| {
                    for mode in [
                        crate::config::PyroWaveDecoder::Cpu,
                        crate::config::PyroWaveDecoder::Gpu,
                    ] {
                        ui.selectable_value(&mut s.pyrowave_decoder, mode, tr(mode.label()));
                    }
                })
                .response
        },
    );
    rows.group(en("Decoder"));
    rows.when(!s.codec.is_pyrowave());
    setting_row(
        ui,
        s,
        rows,
        &["decoder"],
        "Video decoding",
        "Automatic uses hardware GPU decoding with automatic fallback. Software forces CPU decoding.",
        |ui, s| {
            Combo::from_id_salt("decoder")
                .selected_text(decoder_name(s.decoder))
                .show_ui(ui, |ui| {
                    for decoder in [DecoderPreference::Auto, DecoderPreference::Software] {
                        ui.selectable_value(&mut s.decoder, decoder, decoder_name(decoder));
                    }
                })
                .response
        },
    );
    rows.always();
    rows.group("");
    // In every mouse mode: Captured draws it over the picture where the PC sends its position.
    setting_row(
        ui,
        s,
        rows,
        &["cursor_shapes"],
        "Local cursor",
        "Render the mouse cursor locally in Desktop pointer and Automatic modes for zero cursor lag.",
        |ui, s| toggle(ui, &mut s.cursor_shapes),
    );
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
}

/// Renders the MCP Setup Card directly under "Enable MCP computer use" when enabled:
/// the bridge's real state (Ready, Failed with the actual error + Retry, or Stopped),
/// safe read-only JSON snippet, and 1-click Copy MCP config button.
fn draw_mcp_setup_card(
    ui: &mut Ui,
    status: &McpBridgeStatus,
    toast: &mut Option<String>,
    commands: &mut Vec<Command>,
) {
    let (badge_color, badge_label, show_retry, error_detail) = match status {
        McpBridgeStatus::Ready => (*OK, tr(en("MCP bridge ready")), false, None),
        McpBridgeStatus::Failed(err) => (
            *ERROR,
            tr(en("MCP bridge failed to start")),
            true,
            Some(err.as_str()),
        ),
        McpBridgeStatus::Stopped => (*WARN, tr(en("MCP bridge not running")), true, None),
    };
    group_row(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            // The bridge's own state, as it started or did not.
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 20.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, badge_color);
                ui.label(
                    RichText::new(badge_label)
                        .font(semibold(text::BODY))
                        .color(ON_SURFACE),
                );
            });
            if let Some(err) = error_detail {
                ui.label(
                    RichText::new(err)
                        .font(regular(text::LABEL))
                        .color(ON_SURFACE),
                );
            }
            ui.label(
                RichText::new(tr(en("Paste into your MCP client’s server settings.")))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
            ui.add_space(space::S);
            ui.add(
                egui::Label::new(
                    RichText::new(MCP_CLIENT_CONFIG_JSON)
                        .monospace()
                        .size(text::LABEL)
                        .color(ON_SURFACE_VARIANT),
                )
                .wrap(),
            );
            ui.add_space(space::S);
            ui.horizontal(|ui| {
                let copy = quiet_button(ui, en("Copy MCP config"));
                if copy.clicked() {
                    let copied = (crate::platform_hooks::hooks().copy_text)(MCP_CLIENT_CONFIG_JSON);
                    ui.ctx().copy_text(MCP_CLIENT_CONFIG_JSON.to_owned());
                    *toast = Some(
                        if copied {
                            tr(en("MCP config copied."))
                        } else {
                            tr(en("Could not copy MCP config."))
                        }
                        .to_owned(),
                    );
                }
                if show_retry && quiet_button(ui, "Retry").clicked() {
                    commands.push(Command::RetryMcpBridge);
                }
            });
        });
    });
}

#[cfg(test)]
mod mcp_setup_tests {
    use super::*;

    #[test]
    fn mcp_client_config_json_is_valid_and_safe() {
        let parsed: serde_json::Value =
            serde_json::from_str(MCP_CLIENT_CONFIG_JSON).expect("valid MCP JSON");
        let server = &parsed["mcpServers"]["rubylight"];
        assert_eq!(server["command"], "rubylight-mcp");
        assert_eq!(server["args"], serde_json::json!(["--target", "auto"]));
        assert!(
            !MCP_CLIENT_CONFIG_JSON.contains("--dev"),
            "copied MCP config must never include --dev"
        );
        assert!(
            !MCP_CLIENT_CONFIG_JSON.contains("token") && !MCP_CLIENT_CONFIG_JSON.contains("secret"),
            "copied MCP config must never include secrets"
        );
    }

    #[test]
    fn mcp_setup_card_shows_real_failure_and_retry_without_green_ready() {
        crate::theme::own_palette();
        let collect_texts =
            |status: &McpBridgeStatus, click_retry: bool| -> (Vec<String>, Vec<Command>) {
                let ctx = egui::Context::default();
                let mut texts = Vec::new();
                let mut commands = Vec::new();
                let mut toast = None;
                let mut retry_center = None;
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(600.0, 400.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    draw_mcp_setup_card(ui, status, &mut toast, &mut commands);
                });
                out.textures_delta.clear();
                fn collect_texts(
                    shape: &egui::Shape,
                    texts: &mut Vec<String>,
                    retry_center: &mut Option<egui::Pos2>,
                ) {
                    match shape {
                        egui::Shape::Text(t) => {
                            let s = t.galley.text().to_owned();
                            if s == "Retry" {
                                *retry_center = Some(t.pos + t.galley.size() * 0.5);
                            }
                            texts.push(s);
                        }
                        egui::Shape::Vec(v) => {
                            for child in v {
                                collect_texts(child, texts, retry_center);
                            }
                        }
                        _ => {}
                    }
                }
                for clipped in &out.shapes {
                    collect_texts(&clipped.shape, &mut texts, &mut retry_center);
                }
                if click_retry && let Some(pos) = retry_center {
                    for pressed in [true, false] {
                        let raw = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(600.0, 400.0),
                            )),
                            events: vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ],
                            ..Default::default()
                        };
                        let mut click_out = ctx.run_ui(raw, |ui| {
                            draw_mcp_setup_card(ui, status, &mut toast, &mut commands);
                        });
                        click_out.textures_delta.clear();
                    }
                }
                (texts, commands)
            };

        let (ready_texts, _) = collect_texts(&McpBridgeStatus::Ready, false);
        assert!(ready_texts.iter().any(|t| t == "MCP bridge ready"));
        assert!(!ready_texts.iter().any(|t| t == "Retry"));

        let failed = McpBridgeStatus::Failed("bind failed: address already in use".into());
        let (fail_texts, fail_cmds) = collect_texts(&failed, true);
        assert!(!fail_texts.iter().any(|t| t == "MCP bridge ready"));
        assert!(fail_texts.iter().any(|t| t == "MCP bridge failed to start"));
        assert!(
            fail_texts
                .iter()
                .any(|t| t.contains("address already in use"))
        );
        assert!(fail_texts.iter().any(|t| t == "Retry"));
        assert!(matches!(fail_cmds.as_slice(), [Command::RetryMcpBridge]));
    }
}
