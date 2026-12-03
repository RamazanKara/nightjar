//! Settings rows for Controller, Mouse & keyboard, Audio, Streaming, and App sections.

use super::*;

pub(super) fn draw_controls_sections(
    ui: &mut Ui,
    view: &View<'_>,
    commands: &mut Vec<Command>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let screen_keyboard = ctx.screen_keyboard;
    let layered = ctx.layered;
    let links = &mut *ctx.links;
    let jumbo_offered = ctx.jumbo_offered;
    let connection_pcs = ctx.connection_pcs;
    let open_game = ctx.open_game;
    let confirm_reset = &mut *ctx.confirm_reset;
    let test_pc = &mut *ctx.test_pc;
    let mut reset_all = ctx.reset_all;
    let mut open_controllers = ctx.open_controllers;
    let mut open_help = ctx.open_help;
    let mut open_page = ctx.open_page;
    let style = ctx.style;
    let open = ctx.open;
    super::controller_section::draw_controller_section(
        ui,
        view.pads,
        open,
        s,
        rows,
        layered,
        links,
        style,
        &mut open_controllers,
    );
    rows.section(ui, en("Mouse & keyboard"));
    setting_row(ui, s, rows, &["mouse_mode"], "Mouse mode", "Captured locks the cursor for 3D camera look in games. Desktop pointer moves freely like a normal desktop cursor.", |ui, s| {
        Combo::from_id_salt("mouse")
            .selected_text(mouse_name(s.mouse_mode))
            .show_ui(ui, |ui| {
                for mode in [MouseMode::Capture, MouseMode::Absolute] {
                    ui.selectable_value(&mut s.mouse_mode, mode, mouse_name(mode));
                }
            })
            .response
    });
    rows.group(en("Touch & mouse"));
    if s.mouse_mode != MouseMode::Capture {
        unused_with(rows, mouse_name(s.mouse_mode));
    }
    setting_row(ui, s, rows, &["mouse_speed"], "Mouse speed", "Mouse sensitivity when using Captured mouse mode.", |ui, s| slider(ui, &mut s.mouse_speed, 25..=400, 5.0, percent, |rail| rail, |field| field.suffix("%")));
    setting_row(ui, s, rows, &["mouse_nav_buttons"], "Mouse back/forward buttons", "Forward side Back and Forward mouse buttons to the PC.", |ui, s| toggle(ui, &mut s.mouse_nav_buttons));
    setting_row(ui, s, rows, &["native_touchpad"], "Native touchpad gestures", "Send multi-finger touchpad gestures directly to Windows (scrolling and 3/4-finger swipes). Falls back to mouse movement if unsupported.", |ui, s| toggle(ui, &mut s.native_touchpad));
    rows.group(en("Keyboard"));
    if !screen_keyboard {
        rows.note(tr("Not used: this computer has no on-screen keyboard").to_owned(), *ON_SURFACE_VARIANT);
    }
    setting_row(ui, s, rows, &["keyboard_follows_text_fields"], "Auto-open keyboard for text fields", "Automatically opens the on-screen keyboard when a text box is focused on the PC and closes it afterward. Requires PC support.", |ui, s| {
        toggle(ui, &mut s.keyboard_follows_text_fields)
    });
    setting_row(ui, s, rows, &["clipboard_sync"], "Clipboard sync", "Sync copied text between this device and the PC while streaming. Requires clipboard sync enabled on the PC.", |ui, s| {
        toggle(ui, &mut s.clipboard_sync)
    });
    if !layered {
        rows.action("stream_hotkeys");
        setting_row(ui, s, rows, &[], "Stream hotkeys", "Local Nightjar shortcuts during a stream (such as opening Control Center). Change any shortcut that conflicts with a game.", |ui, _| {
            let hotkeys = quiet_button(ui, "Change");
            if hotkeys.clicked() { commands.push(Command::StreamHotkeys); }
            links.push(("stream-hotkeys-link", hotkeys.clone()));
            hotkeys
        });
    }
    if !layered {
        rows.action("keyboard_shortcuts");
        setting_row(ui, s, rows, &[], "Keyboard shortcuts", "Custom key combos (such as Alt+F4) available as one-tap tiles inside the Control Center.", |ui, _| {
            let shortcuts = quiet_button(ui, "Change");
            if shortcuts.clicked() { commands.push(Command::Shortcuts); }
            links.push(("shortcuts-link", shortcuts.clone()));
            shortcuts
        });
    }
    setting_row(ui, s, rows, &["capture_system_keys", "system_keys_fullscreen_only"], "Send system keys", "Send system shortcuts like Alt+Tab and Windows key to the PC instead of this device. In full screen only captures them when full screen.", |ui, s| {
        let current = SystemKeys::from_saved(s.capture_system_keys, s.system_keys_fullscreen_only);
        let mut choice = current;
        let response = Combo::from_id_salt("system-keys").selected_text(tr(system_keys_name(current))).show_ui(ui, |ui| {
            for each in SystemKeys::ALL {
                ui.selectable_value(&mut choice, each, tr(system_keys_name(each)));
            }
        }).response;
        if choice != current {
            (s.capture_system_keys, s.system_keys_fullscreen_only) = choice.to_saved();
        }
        response
    });
    setting_row(ui, s, rows, &["right_alt_as_meta"], "Right Alt as Windows key", "Map Right Alt to the Windows/Command key. Leave off if you need AltGr for typing special characters.", |ui, s| toggle(ui, &mut s.right_alt_as_meta));

    rows.section(ui, en("Audio"));
    setting_row(ui, s, rows, &["audio"], "Audio channels", "Choose Stereo for headphones or two speakers, or 5.1/7.1/7.1.4 surround if your speakers and PC support it.", |ui, s| {
        Combo::from_id_salt("audio")
            .selected_text(audio_name(s.audio))
            .show_ui(ui, |ui| {
                for channels in [AudioChannels::Stereo, AudioChannels::Surround51, AudioChannels::Surround71] {
                    ui.selectable_value(&mut s.audio, channels, audio_name(channels));
                }
                if (crate::platform_hooks::hooks().offers_714)() {
                    ui.selectable_value(&mut s.audio, AudioChannels::Surround714, audio_name(AudioChannels::Surround714));
                }
            })
            .response
    });
    setting_row(ui, s, rows, &["play_audio_on_host"], "Keep PC audio playing", "Keep game audio playing on the PC's speakers as well as this device.", |ui, s| {
        toggle(ui, &mut s.play_audio_on_host)
    });
    setting_row(ui, s, rows, &["microphone"], "Microphone forwarding", "Send this device's microphone to the PC for voice chat. Toggle mute from the Control Center; requires PC support.", |ui, s| {
        toggle(ui, &mut s.microphone)
    });
    rows.when(s.microphone);
    setting_row(ui, s, rows, &["mic_input_device"], "Microphone device", "Choose which microphone is sent to the PC. System default follows your OS input; picking a specific device on Windows bypasses system echo cancellation.", |ui, s| {
        let devices = (crate::platform_hooks::hooks().audio_recording_devices)();
        let shown = if s.mic_input_device.is_empty() {
            tr("System default").to_owned()
        } else {
            s.mic_input_device.clone()
        };
        Combo::from_id_salt("mic-input-device")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut s.mic_input_device, String::new(), tr("System default"));
                if !s.mic_input_device.is_empty() && !devices.iter().any(|name| name == &s.mic_input_device) {
                    let saved = s.mic_input_device.clone();
                    let label = trf("{} (disconnected)", &[&saved]);
                    ui.selectable_value(&mut s.mic_input_device, saved, label);
                }
                for name in devices {
                    ui.selectable_value(&mut s.mic_input_device, name.clone(), name);
                }
            })
            .response
    });
    setting_row(ui, s, rows, &["mic_echo_cancel"], "Echo cancellation", "Prevents stream audio from echoing back into your microphone. Automatic turns off for headphones; pick On if echo persists.", |ui, s| {
        Combo::from_id_salt("mic-echo-cancel").selected_text(tr(s.mic_echo_cancel.label())).show_ui(ui, |ui| {
            for mode in crate::config::MicEcho::ALL {
                ui.selectable_value(&mut s.mic_echo_cancel, mode, tr(mode.label()));
            }
        }).response
    });
    setting_row(ui, s, rows, &["mic_noise_suppression"], "Noise suppression", "Reduces steady background noise like fans from your microphone (~7 ms delay).", |ui, s| {
        toggle(ui, &mut s.mic_noise_suppression)
    });
    setting_row(ui, s, rows, &["mic_auto_gain"], "Automatic gain", "Automatically evens out microphone volume if your voice sounds too quiet or too loud.", |ui, s| {
        toggle(ui, &mut s.mic_auto_gain)
    });
    setting_row(ui, s, rows, &["mic_gain"], "Microphone gain", "Adjusts microphone volume before sending to the PC.", |ui, s| {
        let step = f64::from(crate::config::MIC_GAIN_STEP);
        slider(ui, &mut s.mic_gain, crate::config::MIC_GAIN, step, percent, |rail| rail.step_by(step), |field| field.suffix("%"))
    });
    rows.always();
    setting_row(ui, s, rows, &["audio_output_device"], "Audio output device", "Choose which speaker or headset plays stream audio. System default follows your OS audio output.", |ui, s| {
        let devices = (crate::platform_hooks::hooks().audio_playback_devices)();
        let shown = if s.audio_output_device.is_empty() {
            tr("System default").to_owned()
        } else {
            s.audio_output_device.clone()
        };
        Combo::from_id_salt("audio-output-device")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut s.audio_output_device, String::new(), tr("System default"));
                if !s.audio_output_device.is_empty() && !devices.iter().any(|name| name == &s.audio_output_device) {
                    let saved = s.audio_output_device.clone();
                    let label = trf("{} (disconnected)", &[&saved]);
                    ui.selectable_value(&mut s.audio_output_device, saved, label);
                }
                for name in devices {
                    ui.selectable_value(&mut s.audio_output_device, name.clone(), name);
                }
            })
            .response
    });
    setting_row(ui, s, rows, &["mute_audio"], "Mute audio", "Mutes stream playback on this device while keeping microphone forwarding and PC audio active.", |ui, s| toggle(ui, &mut s.mute_audio));
    setting_row(ui, s, rows, &["audio_passthrough"], "Audio passthrough", "Receive uncompressed PCM audio from the PC (~1.5 Mbps stereo, up to 6 Mbps for 7.1). Leave off on slow networks; requires PC support.", |ui, s| {
        toggle(ui, &mut s.audio_passthrough)
    });

    rows.section(ui, en("Streaming"));
    setting_row(ui, s, rows, &["overlay", "overlay_mode"], "Performance overlay", "Displays live stream stats. Compact shows one line (FPS, ping, loss); Statistics and Debug show full diagnostics.", |ui, s| {
        let shown = if s.overlay { tr(s.overlay_mode.label()) } else { tr("Off") };
        Combo::from_id_salt("overlay-mode").selected_text(shown).show_ui(ui, |ui| {
            if ui.selectable_label(!s.overlay, tr("Off")).clicked() { s.overlay = false; }
            for mode in crate::config::OverlayMode::ALL {
                if ui.selectable_label(s.overlay && s.overlay_mode == mode, tr(mode.label())).clicked() {
                    (s.overlay, s.overlay_mode) = (true, mode);
                }
            }
        }).response
    });
    // Never left out: a PC's, game's or profile's settings can show the overlay for theirs.
    rows.unused(s.overlay, || trf("Not used without {}", &[&tr("Performance overlay")]));
    setting_row(ui, s, rows, &["overlay_position"], "Overlay position", "Screen corner for the performance overlay.", |ui, s| {
        Combo::from_id_salt("overlay-position").selected_text(tr(s.overlay_position.label())).show_ui(ui, |ui| {
            for corner in crate::config::OverlayCorner::ALL {
                ui.selectable_value(&mut s.overlay_position, corner, tr(corner.label()));
            }
        }).response
    });
    rows.unused(s.overlay, || trf("Not used without {}", &[&tr("Performance overlay")]));
    setting_row(ui, s, rows, &["overlay_opacity"], "Overlay opacity", "Lower it to see more of the game through the overlay and soften it on OLED screens; text gets harder to read over bright scenes. 100% keeps the usual look.", |ui, s| {
        slider(ui, &mut s.overlay_opacity, nightjar_policy::overlay::OPACITY, 5.0, percent, |rail| rail.step_by(5.0), |field| field.suffix("%"))
    });
    rows.always();
    // A PC's own page tests that PC; the main settings test the paired one chosen. Every
    // paired PC has ping, jitter and loss; the speed where it has a test (`network_test`).
    if let Some(pc) = network_test_pc(connection_pcs, *test_pc) {
        rows.action("connection_test");
        rows.room(if connection_pcs.len() > 1 { TEST_PC_W } else { 0.0 });
        setting_row(ui, s, rows, &[], "Connection test", "Tests network latency, jitter, packet loss, and download speed to your PC.", |ui, _| {
            let action = if pc.reach == Reach::Online {
                let button = quiet_button(ui, "Test");
                if button.clicked() { commands.push(Command::NetworkTest { host: pc.id, calibrate: false }); }
                button
            } else {
                offline(ui)
            };
            if connection_pcs.len() > 1 { test_pc_choice(ui, "speed-test-pc", connection_pcs, pc, test_pc); }
            action
        });
    }
    rows.group(en("Connection"));
    setting_row(ui, s, rows, &["auto_reconnect"], "Auto-reconnect", "Automatically reconnects to your running game if the connection drops (up to 5 tries per minute).", |ui, s| {
        toggle(ui, &mut s.auto_reconnect)
    });
    setting_row(ui, s, rows, &["client_roaming", "roaming_metered"], "Seamless network roaming", "Keeps streams alive when switching networks instead of dropping. Any network also roams onto mobile data; requires PC support.", |ui, s| {
        let current = Roaming::from_saved(s.client_roaming, s.roaming_metered);
        let mut choice = current;
        let response = Combo::from_id_salt("roaming").selected_text(tr(roaming_name(current))).show_ui(ui, |ui| {
            for each in Roaming::ALL {
                ui.selectable_value(&mut choice, each, tr(roaming_name(each)));
            }
        }).response;
        if choice != current {
            (s.client_roaming, s.roaming_metered) = choice.to_saved();
        }
        response
    });
    setting_row(ui, s, rows, &["network_grace_ms"], "Network dropout timeout", "How long to wait during a network outage before ending the stream. Raise if brief drops disconnect you; the PC timeout must match.", |ui, s| {
        use nightjar_policy::recovery::{network_grace_choice_s, NETWORK_GRACE_CHOICES_S};
        let current = network_grace_choice_s(s.network_grace_ms);
        // Off keeps a value that is already off; another choice is off at the default.
        let off_ms = if current == 0 { s.network_grace_ms } else { Settings::default().network_grace_ms };
        Combo::from_id_salt("network-grace").selected_text(network_grace_name(current)).show_ui(ui, |ui| {
            for seconds in NETWORK_GRACE_CHOICES_S {
                if ui.selectable_label(current == seconds, network_grace_name(seconds)).clicked() {
                    s.network_grace_ms = if seconds == 0 { off_ms } else { seconds * 1000 };
                }
            }
        }).response
    });
    // Receive coalescing on Windows, UDP_GRO on Linux; macOS's engine does neither.
    if cfg!(any(target_os = "linux", windows)) {
        setting_row(ui, s, rows, &["receive_coalescing"], "Batch incoming video packets", "Reads video packets in batches to reduce CPU overhead at high bitrates. Turn off if video looks blocky or black.", |ui, s| {
            toggle(ui, &mut s.receive_coalescing)
        });
    }
    // Only a PC that offers more than stock packets can use jumbo frames; on the main
    // settings, one saved PC that does is enough to show the row.
    rows.when(jumbo_offered);
    setting_row(ui, s, rows, &["jumbo_frames"], "Jumbo frames (9000-byte)", "Uses larger 9000-byte packets on wired networks configured for jumbo frames. Adds a brief startup check; falls back automatically if unsupported.", |ui, s| {
        toggle(ui, &mut s.jumbo_frames)
    });
    rows.always();
    setting_row(ui, s, rows, &["internet_play"], "Play over the internet", "Connect to your PC from outside your home network without port forwarding. Connect once on your home network first.", |ui, s| {
        toggle(ui, &mut s.internet_play)
    });
    setting_row(ui, s, rows, &["hide_connection_warnings"], "Hide connection warnings", "Hides in-stream poor connection banners once your network is already tuned.", |ui, s| {
        toggle(ui, &mut s.hide_connection_warnings)
    });
    rows.group("");
    // Never left out: a PC's, game's or profile's settings can show the overlay for theirs.
    rows.unused(s.overlay, || trf("Not used without {}", &[&tr("Performance overlay")]));
    setting_row(ui, s, rows, &["compact_overlay_device_info"], "Battery and clock in compact overlay", "Display battery percentage and local time inside the compact performance overlay.", |ui, s| {
        toggle(ui, &mut s.compact_overlay_device_info)
    });
    rows.always();
    setting_row(ui, s, rows, &["dual_screen"], "Dual screen mode", "Mirror the stream onto a connected second screen (audio and controllers stay on the main screen). Requires PC support.", |ui, s| {
        toggle(ui, &mut s.dual_screen)
    });
    // Never left out: a PC's, game's or profile's settings can turn Dual screen mode on for theirs.
    rows.unused(s.dual_screen, || trf("Not used without {}", &[&tr("Dual screen mode")]));
    let own_size = tr("Second screen’s own size");
    setting_row(ui, s, rows, &["second_screen_width", "second_screen_height"], "Second screen resolution", "Video resolution sent to the second screen.", |ui, s| {
        let shown = if s.second_screen_width == 0 { own_size.to_owned() } else { format!("{}x{}", s.second_screen_width, s.second_screen_height) };
        Combo::from_id_salt("second-screen-resolution").selected_text(shown).show_ui(ui, |ui| {
            let mut v = (s.second_screen_width, s.second_screen_height);
            ui.selectable_value(&mut v, (0, 0), own_size);
            for (w, h) in SECOND_SCREEN_RESOLUTIONS {
                ui.selectable_value(&mut v, (w, h), format!("{w}x{h}"));
            }
            (s.second_screen_width, s.second_screen_height) = v;
        }).response
    });
    rows.always();
    // A game's menu reads it from the main settings.
    if !layered {
        setting_row(ui, s, rows, &["input_only_any_host"], "Input-only on any PC", "Allows input-only sessions on PCs that lack native Remote Input by using a tiny (<1 Mbps) background stream.", |ui, s| {
            toggle(ui, &mut s.input_only_any_host)
        });
        draw_wake_relay_row(ui, s, rows, ctx.wake_relay, commands);
    }

    if !layered {
        rows.section(ui, en("App"));
        setting_row(ui, s, rows, &["theme"], "Theme", "Choose app appearance: System matches your OS, Light stays bright, Dark uses dark surfaces, and OLED black uses pure black.", |ui, s| {
            Combo::from_id_salt("theme").selected_text(tr(s.theme.label())).show_ui(ui, |ui| {
                for theme in crate::config::Theme::ALL {
                    ui.selectable_value(&mut s.theme, theme, tr(theme.label()));
                }
            }).response
        });
        setting_row(ui, s, rows, &["language"], "Language", "Display language for Nightjar menus.", |ui, s| {
            Combo::from_id_salt("language")
                .selected_text(drawable_language_name(ui, s.language))
                .show_ui(ui, |ui| {
                    for language in Language::ALL {
                        ui.selectable_value(&mut s.language, language, drawable_language_name(ui, language));
                    }
                })
                .response
        });
        setting_row(ui, s, rows, &["open_on_start", "console_home"], "Startup screen", "Choose what opens at launch: Home, PC list, or a cancelable 3-second countdown to launch your last or favorite game.", |ui, s| {
            let current = start_screen(s);
            let mut choice = current;
            let name = |screen: StartScreen| start_screen_name(screen, open_game.as_deref());
            let response = Combo::from_id_salt("open-on-start").selected_text(name(current)).show_ui(ui, |ui| {
                // A chosen game is on the list once a game was chosen.
                for each in StartScreen::ALL.into_iter().filter(|each| *each != StartScreen::Chosen || open_game.is_some() || current == StartScreen::Chosen) {
                    ui.selectable_value(&mut choice, each, name(each));
                }
            }).response;
            if choice != current {
                set_start_screen(s, choice);
            }
            response
        });
        rows.action("help");
        setting_row(ui, s, rows, &[], "Help", "Setup guide, pairing instructions, and common fixes.", |ui, _| {
            let button = quiet_button(ui, "Open help");
            open_help = button.clicked();
            button
        });
        rows.action("report_problem");
        setting_row(ui, s, rows, &[], "Report a problem", "Save a diagnostic bundle with personal details stripped.", |ui, _| {
            let button = quiet_button(ui, "Save report");
            if button.clicked() { commands.push(Command::ReportProblem); }
            button
        });
        let self_updates = (crate::platform_hooks::hooks().self_update_checks)();
        if self_updates {
            rows.action("check_updates_now");
            setting_row(ui, s, rows, &[], "Check for updates now", "Check immediately for a newer Nightjar release.", |ui, _| {
                let button = quiet_button(ui, "Check now");
                if button.clicked() { commands.push(Command::CheckUpdatesNow); }
                button
            });
        }
        setting_row(ui, s, rows, &["quick_resume"], "Quick resume", "Jump straight back into a running game when selecting a PC, skipping the game list. Open the library from the PC menu if needed.", |ui, s| {
            toggle(ui, &mut s.quick_resume)
        });
        rows.action("pin_lock");
        setting_row(ui, s, rows, &[], "PIN lock", "Require a PIN to open Nightjar or start a stream.", |ui, _| {
            let set = ctx.pin.as_ref().is_some_and(|p| p.store.has_pin());
            let button = quiet_button(ui, if set { en("Change PIN lock") } else { en("Set up") });
            if button.clicked()
                && let Some(pin) = ctx.pin.as_mut() { pin.open_settings(); }
            button
        });
        if self_updates {
            setting_row(ui, s, rows, &["check_updates"], "Check for updates automatically", "Check for updates automatically at startup without installing anything on its own.", |ui, s| {
                toggle(ui, &mut s.check_updates)
            });
        }
        if let Some(on) = ctx.sign_in {
            rows.action("sign_in");
            setting_row(ui, s, rows, &[], "Launch at sign-in", "Start Nightjar automatically when you sign in to your computer.", |ui, _| {
                let mut wanted = on;
                let response = toggle(ui, &mut wanted);
                if wanted != on {
                    commands.push(Command::SetSignIn(wanted));
                }
                response
            });
        }
        setting_row(ui, s, rows, &["windowed_launcher"], "Windowed launcher", "Keep Nightjar menus in a regular window even when streams use Fullscreen or Borderless. Handy for moving Nightjar between monitors.", |ui, s| {
            toggle(ui, &mut s.windowed_launcher)
        });
        // Home's card size, which a PC's library and All games follow too: Small or Medium.
        setting_row(ui, s, rows, &["home_card_size"], "Compact game grid", "Show smaller cover art to fit more games on screen.", |ui, s| {
            let mut small = s.home_card_size == crate::config::CardSize::Small;
            let response = toggle(ui, &mut small);
            if small != (s.home_card_size == crate::config::CardSize::Small) {
                s.home_card_size = if small { crate::config::CardSize::Small } else { crate::config::CardSize::Medium };
            }
            response
        });
        setting_row(ui, s, rows, &["show_debug_settings"], "Show debug settings", "Reveal the Debug section for troubleshooting and benchmarking. Any changed Debug setting stays visible even when off.", |ui, s| {
            toggle(ui, &mut s.show_debug_settings)
        });
        rows.action("about_app");
        setting_row(ui, s, rows, &[], "About", "App version, open-source licenses, and credits.", |ui, _| {
            let button = quiet_button(ui, "Open");
            if button.clicked() { open_page = Some(Screen::About); }
            links.push(("about-link", button.clone()));
            button
        });
        rows.action("logs");
        setting_row(ui, s, rows, &[], "Logs", "Open the folder containing Nightjar's log files.", |ui, _| {
            let button = quiet_button(ui, "Open logs folder");
            if button.clicked() { commands.push(Command::OpenLogs); }
            button
        });
        let reset_label = if *confirm_reset {
            rows.note(tr("Every setting on this page goes back to its default. Your language, PCs, games, profiles, PIN lock, controller buttons, shortcuts and anything not on this page stay as they are. This can’t be undone.").to_owned(), *WARN);
            en("Reset all settings?")
        } else {
            en("Reset all settings")
        };
        rows.action("reset_all");
        setting_row(ui, s, rows, &[], reset_label, "Reset all settings to defaults. Paired PCs, games, profiles, and language are kept.", |ui, _| {
            if *confirm_reset {
                if primary_button(ui, "Reset all").clicked() {
                    reset_all = true;
                    *confirm_reset = false;
                }
                let cancel = quiet_button(ui, "Cancel");
                if cancel.clicked() { *confirm_reset = false; }
                cancel
            } else {
                let button = quiet_button(ui, "Reset all…");
                if button.clicked() { *confirm_reset = true; }
                button
            }
        });
        rows.group(en("Accessibility"));
        setting_row(ui, s, rows, &["ui_zoom"], "Interface scale", "Scale menu text and buttons without affecting stream video. Auto adapts to your screen resolution.", |ui, s| {
            let name = |zoom: u32| if zoom == 0 { tr("Auto (follows the screen)").to_owned() } else { format!("{}%", crate::config::nearest_zoom(zoom)) };
            Combo::from_id_salt("ui-zoom")
                .selected_text(name(s.ui_zoom))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.ui_zoom, 0, name(0));
                    for step in UI_ZOOM_STEPS {
                        ui.selectable_value(&mut s.ui_zoom, step, name(step));
                    }
                })
                .response
        });
        setting_row(ui, s, rows, &["high_contrast"], "High contrast", "Pure black backgrounds, higher text contrast, and thicker focus outlines.", |ui, s| {
            toggle(ui, &mut s.high_contrast)
        });
        setting_row(ui, s, rows, &["reduce_motion"], "Reduce motion", "Disable menu animations and transitions, or follow your system preference.", |ui, s| {
            Combo::from_id_salt("reduce-motion")
                .selected_text(reduce_motion_name(s.reduce_motion))
                .show_ui(ui, |ui| {
                    for mode in [ReduceMotion::System, ReduceMotion::Reduce, ReduceMotion::Full] {
                        ui.selectable_value(&mut s.reduce_motion, mode, reduce_motion_name(mode));
                    }
                })
                .response
        });
    }
    ctx.reset_all = reset_all;
    ctx.open_controllers = open_controllers;
    ctx.open_help = open_help;
    ctx.open_page = open_page;
}

fn wake_relay_status_note(status: &WakeRelayView) -> Option<(String, bool)> {
    if status.conflict {
        return Some((
            tr("Already running outside Nightjar (nightjar wake-relay).").to_owned(),
            true,
        ));
    }
    if status.paused_for_stream {
        return Some((tr("Paused while streaming.").to_owned(), false));
    }
    if status.running {
        let mut parts = Vec::new();
        let mut warn = false;
        if status.targets > 0 {
            let pcs = if status.targets == 1 {
                tr("1 PC").to_owned()
            } else {
                trf("{} PCs", &[&status.targets])
            };
            let devs = match status.devices {
                0 => tr("no devices").to_owned(),
                1 => tr("1 device").to_owned(),
                n => trf("{} devices", &[&n]),
            };
            parts.push(trf("Relaying for {} ({}).", &[&pcs, &devs]));
        } else if status.refused > 0 {
            warn = true;
            if status.refused == 1 {
                parts.push(tr("Not enrolled yet: 1 PC refused this relay.").to_owned());
            } else {
                parts.push(trf("Not enrolled yet: {} PCs refused this relay.", &[&status.refused]));
            }
        } else {
            parts.push(tr("Waiting for a paired PC on this network to allow away wake relays.").to_owned());
        }
        if let Some(last) = &status.last_wake {
            parts.push(trf("Last wake: {}.", &[&last]));
        }
        if status.symmetric_nat {
            warn = true;
            parts.push(tr("Symmetric NAT: only devices behind a cone NAT can reach this relay.").to_owned());
        }
        if let Some(error) = &status.error {
            warn = true;
            parts.push(error.clone());
        }
        return Some((parts.join(" "), warn));
    }
    if let Some(error) = &status.error {
        return Some((error.clone(), true));
    }
    if status.has_saved {
        return Some((tr("Off (enrollments kept for next start).").to_owned(), false));
    }
    None
}

fn draw_wake_relay_row(
    ui: &mut Ui,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    status: &WakeRelayView,
    commands: &mut Vec<Command>,
) {
    if let Some((note, warn)) = wake_relay_status_note(status) {
        rows.note(note, if warn { *WARN } else { *ON_SURFACE_VARIANT });
    }
    let shown = setting_row(ui, s, rows, &["wake_relay"], "Remote wake relay", "Let your paired remote devices wake sleeping PCs on this local network through this computer without port forwarding.", |ui, s| toggle(ui, &mut s.wake_relay)).is_some();
    if !shown || status.conflict {
        return;
    }
    let can_reenroll = s.wake_relay && status.running && !status.paused_for_stream;
    let can_leave = status.running || status.has_saved;
    if !can_reenroll && !can_leave {
        return;
    }
    group_row(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Wake relay actions")).font(regular(text::CAPTION)).color(ON_SURFACE_VARIANT));
            ui.add_space(space::S);
            ui.add_enabled_ui(!status.busy, |ui| {
                if can_reenroll && quiet_button(ui, "Re-enroll").clicked() {
                    commands.push(Command::WakeRelayReenroll);
                }
                if can_leave && quiet_button(ui, "Leave").clicked() {
                    commands.push(Command::WakeRelayLeave);
                }
            });
        });
    });
}
