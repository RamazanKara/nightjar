//! Settings rows for Controller, Mouse & keyboard, Audio, Streaming, and App sections.

use super::*;

pub(in crate::ui) fn mac_command_key_row(ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>) {
    setting_row(
        ui,
        s,
        rows,
        &["macos_command_key"],
        en("Command key"),
        en(
            "Choose what the Command key sends during a stream. Windows key requires Send system keys; otherwise Command stays with this Mac. Pick Ctrl so copy, paste and undo work as on a Mac; local shortcuts stay on this Mac outside capture.",
        ),
        |ui, s| {
            widgets::choice(
                ui,
                "macos-command-key",
                &mut s.macos_command_key,
                crate::config::MacCommandKey::ALL,
                |v| tr(v.label()),
            )
        },
    );
}

pub(in crate::ui) fn mic_input_channel_label(
    channel: &crate::platform_hooks::AudioInputChannel,
) -> String {
    let base = if channel.name.trim().is_empty() {
        let key = match channel.label {
            1 => en("Input {} (left)"),
            2 => en("Input {} (right)"),
            3 => en("Input {} (center)"),
            42 => en("Input {} (mono)"),
            _ => en("Input {}"),
        };
        trf(key, &[&channel.index])
    } else {
        format!("{}: {}", channel.index, channel.name.trim())
    };
    let lower_name = channel.name.to_ascii_lowercase();
    let already_says_loopback = lower_name.contains("loopback")
        || lower_name.contains("loop-back")
        || lower_name.contains("loop back");
    if channel.loopback && !already_says_loopback {
        trf("{} (loopback)", &[&base])
    } else {
        base
    }
}

pub(super) fn mic_input_channel_picker(
    ui: &mut Ui,
    selected: &mut u32,
    channels: &[crate::platform_hooks::AudioInputChannel],
) -> Response {
    let shown = if *selected == 0 {
        tr("Automatic").to_owned()
    } else if let Some(ch) = channels.iter().find(|c| c.index == *selected) {
        mic_input_channel_label(ch)
    } else {
        trf("Input {} (not on this device)", &[&*selected])
    };
    Combo::from_id_salt("mic-input-channel")
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(selected, 0, tr("Automatic"));
            if *selected > 0 && !channels.iter().any(|c| c.index == *selected) {
                let saved = *selected;
                let label = trf("Input {} (not on this device)", &[&saved]);
                ui.selectable_value(selected, saved, label);
            }
            for ch in channels {
                ui.selectable_value(selected, ch.index, mic_input_channel_label(ch));
            }
        })
        .response
}

pub(in crate::ui) fn mac_mic_channel_row(
    ui: &mut Ui,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    channels: &[crate::platform_hooks::AudioInputChannel],
) {
    setting_row(
        ui,
        s,
        rows,
        &["mic_input_channel"],
        en("Microphone input"),
        en(
            "Choose which input channel to send when a microphone has several inputs. Automatic excludes inputs labelled as loopback so game audio is never mixed in by itself.",
        ),
        |ui, s| mic_input_channel_picker(ui, &mut s.mic_input_channel, channels),
    );
}

#[cfg(test)]
pub(in crate::ui) fn draw_mac_rows_preview(
    ui: &mut Ui,
    settings: &mut Settings,
    channels: &[crate::platform_hooks::AudioInputChannel],
    defaults: &'static Settings,
    open_previews: &mut Vec<&'static str>,
) {
    let mut rows = Rows {
        open: en("Mouse & keyboard"),
        query: Query::default(),
        pass: 0,
        hits: Vec::new(),
        at: 0,
        also: None,
        found: [0; SECTION_COUNT],
        layer: None,
        screen: Screen::Settings,
        commands_offered: true,
        layer_id: Id::unique("mac-keys-mic-preview"),
        display_modes: true,
        profile: None,
        sources: &[],
        own: "",
        tv: false,
        apple_tv: false,
        ios: false,
        touch_screen: false,
        section: en("Mouse & keyboard"),
        group: "",
        heading: None,
        only: &[],
        part: None,
        line: None,
        above: None,
        actions: Vec::new(),
        shown: true,
        more: [true; SECTION_COUNT],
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
        open_previews,
        customized: None,
    };
    rows.open = en("Mouse & keyboard");
    rows.section = en("Mouse & keyboard");
    mac_command_key_row(ui, settings, &mut rows);
    ui.add_space(12.0);
    ui.separator();
    ui.add_space(12.0);
    rows.open = en("Audio");
    rows.section = en("Audio");
    mac_mic_channel_row(ui, settings, &mut rows, channels);
}

pub(super) fn draw_controls_sections(
    ui: &mut Ui,
    view: &View<'_>,
    commands: &mut Vec<Command>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let _ = ctx.screen_keyboard;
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
        view.hosts,
        ctx.screen,
        view.pads,
        ctx.pad_rumble_support,
        open,
        s,
        rows,
        layered,
        ctx.layers,
        links,
        style,
        commands,
        ctx.studio,
        ctx.saved_shortcuts,
        ctx.controller_test,
        &mut open_controllers,
        &mut open_page,
    );
    rows.section(ui, en("Mouse & keyboard"));
    // An Apple TV takes no mouse.
    if open == en("Mouse & keyboard") && !rows.listing() && !rows.apple_tv {
        super::pointer_pad::draw(ui, s, rows, links);
    }
    if rows.ios {
        setting_row(
            ui,
            s,
            rows,
            &["touch_mode"],
            "Touch mode",
            "How screen touches control the PC: Trackpad moves relatively with acceleration, Touchpad emulates a laptop pad, Direct touch clicks where you tap, Local cursor moves a local pointer, and Multi-touch forwards touches to Windows.",
            |ui, s| {
                use nightjar_policy::touch_modes::TouchMode as M;
                Combo::from_id_salt("touch-mode")
                    .selected_text(tr(super::ios::touch_mode_name(s.touch_mode)))
                    .show_ui(ui, |ui| {
                        for mode in [
                            M::Trackpad,
                            M::Touchpad,
                            M::Direct,
                            M::LocalCursor,
                            M::MultiTouch,
                            M::Off,
                        ] {
                            ui.selectable_value(
                                &mut s.touch_mode,
                                mode,
                                tr(super::ios::touch_mode_name(mode)),
                            );
                        }
                    })
                    .response
            },
        );
        super::shortcut_panel::draw(ui, s, rows, ctx.saved_shortcuts, commands);
    }
    super::finger_tap_rows::draw(ui, s, rows, ctx.taps_kept);
    if rows.ios {
        setting_row(
            ui,
            s,
            rows,
            &["pinch_to_zoom"],
            "Pinch to zoom",
            "Use a two-finger pinch gesture to zoom and pan the stream picture.",
            |ui, s| toggle(ui, &mut s.pinch_to_zoom),
        );
    }
    let tv = rows.tv;
    setting_row(
        ui,
        s,
        rows,
        &["mouse_mode"],
        "Mouse mode",
        // The TV's app offers no Automatic.
        if tv {
            en(
                "Captured passes on how far the mouse or remote moves, as games expect. Desktop pointer puts the PC’s pointer where you point, for the desktop and menus.",
            )
        } else {
            en(
                "Automatic captures the mouse when a game takes it and gives you a desktop pointer drawn by this device when the PC shows its pointer; on PCs that can’t report their pointer it stays Captured. Pick Captured or Desktop pointer to keep one mode for every game.",
            )
        },
        |ui, s| {
            // On a TV (webOS), Automatic falls back to Captured at runtime: show Captured or Desktop pointer only.
            let current = super::tv::effective_tv_mouse_mode(tv, s.mouse_mode);
            let mut choice = current;
            let response = Combo::from_id_salt("mouse")
                .selected_text(mouse_name(current))
                .show_ui(ui, |ui| {
                    for mode in [
                        MouseMode::Automatic,
                        MouseMode::Capture,
                        MouseMode::Absolute,
                    ] {
                        if tv && mode == MouseMode::Automatic {
                            continue;
                        }
                        ui.selectable_value(&mut choice, mode, mouse_name(mode));
                    }
                })
                .response;
            if choice != current {
                s.mouse_mode = choice;
            }
            response
        },
    );
    rows.unused(s.mouse_mode == MouseMode::Automatic, || {
        not_used_with(mouse_name(s.mouse_mode))
    });
    rows.unused(s.camera_drag_available(cfg!(target_os = "macos")), || {
        not_used_with(tr("Ignore the Mac's pointer acceleration"))
    });
    setting_row(
        ui,
        s,
        rows,
        &["right_drag_camera"],
        "Capture mouse on right drag",
        "In Automatic mode, hold the right mouse button to turn the camera, then release it to put the pointer back. Turn this on if the camera spins too fast in games that keep the pointer visible.",
        |ui, s| toggle(ui, &mut s.right_drag_camera),
    );
    rows.group(en("Touch & mouse"));
    setting_row(
        ui,
        s,
        rows,
        &["pointer_region_lock"],
        "Lock pointer to stream window",
        if cfg!(target_os = "macos") {
            en(
                "Confines the mouse cursor inside the stream video area in windowed or multi-monitor play. Releases automatically on Command+Tab, when the Control Center opens, or when you free the mouse.",
            )
        } else {
            en(
                "Confines the mouse cursor inside the stream video area in windowed or multi-monitor play. Releases automatically on Alt+Tab, when the Control Center opens, or when you free the mouse.",
            )
        },
        |ui, s| toggle(ui, &mut s.pointer_region_lock),
    );
    // Automatic moves the PC's pointer as Captured does while a game holds it.
    rows.unused(s.mouse_mode != MouseMode::Absolute, || {
        not_used_with(mouse_name(s.mouse_mode))
    });
    setting_row(
        ui,
        s,
        rows,
        &["mouse_speed"],
        "Mouse speed",
        "Mouse sensitivity when using Captured mouse mode.",
        |ui, s| {
            slider(
                ui,
                &mut s.mouse_speed,
                25..=400,
                5.0,
                percent,
                |rail| rail,
                |field| field.suffix("%"),
            )
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["scroll_speed"],
        "Scroll speed",
        "How far the PC scrolls for a mouse wheel or a trackpad, not for fingers on the screen. Lower it if scrolling is too fast.",
        |ui, s| {
            // An iPad's trackpad turns far more than a wheel's notches, so its speeds are the low ones:
            // the rail runs in ratios, which gives them room.
            log_slider(
                ui,
                &mut s.scroll_speed,
                1..=300,
                1.0,
                percent,
                |rail| rail.logarithmic(true).step_by(1.0),
                |field| field.suffix("%"),
            )
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["mouse_nav_buttons"],
        "Mouse back/forward buttons",
        "Forward side Back and Forward mouse buttons to the PC.",
        |ui, s| toggle(ui, &mut s.mouse_nav_buttons),
    );
    setting_row(
        ui,
        s,
        rows,
        &["native_touchpad", "exclusive_trackpad"],
        "Native touchpad gestures",
        if cfg!(target_os = "macos") {
            en(
                "Send trackpad gestures to a compatible PC. Exclusive keeps swipes on the PC while the mouse is captured, except for gestures macOS reserves.",
            )
        } else {
            en(
                "With a desktop pointer, one finger moves this device's pointer and two or more go to the PC, for scrolling and 3/4-finger swipes. With a captured mouse, every finger goes to the PC. A PC that takes no touchpad fingers gets a mouse as before.",
            )
        },
        |ui, s| {
            if !cfg!(target_os = "macos") {
                return toggle(ui, &mut s.native_touchpad);
            }
            let mut choice = (s.native_touchpad, s.native_touchpad && s.exclusive_trackpad);
            let current = choice;
            let response = Combo::from_id_salt("trackpad-gestures")
                .selected_text(tr(trackpad_name(choice)))
                .show_ui(ui, |ui| {
                    for each in [(false, false), (true, false), (true, true)] {
                        ui.selectable_value(&mut choice, each, tr(trackpad_name(each)));
                    }
                })
                .response;
            if choice != current {
                (s.native_touchpad, s.exclusive_trackpad) = choice;
            }
            response
        },
    );
    rows.group(en("Keyboard"));
    setting_row(
        ui,
        s,
        rows,
        &["keyboard_follows_text_fields"],
        "Auto-open keyboard for text fields",
        "Opens the on-screen keyboard when you reach a text box on the PC by touch or with a controller, not after a mouse click or typing, and closes it afterward. Requires PC support.",
        |ui, s| toggle(ui, &mut s.keyboard_follows_text_fields),
    );
    setting_row(
        ui,
        s,
        rows,
        &["clipboard_sync"],
        "Clipboard sync",
        "Sync copied text between this device and the PC while streaming. Requires clipboard sync enabled on the PC.",
        |ui, s| toggle(ui, &mut s.clipboard_sync),
    );
    if !layered {
        rows.action("stream_hotkeys");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Stream hotkeys",
            "Local Nightjar shortcuts during a stream (such as opening Control Center). Change any shortcut that conflicts with a game.",
            |ui, _| {
                let hotkeys = quiet_button(ui, "Change");
                if hotkeys.clicked() {
                    commands.push(Command::StreamHotkeys);
                }
                links.push(("stream-hotkeys-link", hotkeys.clone()));
                hotkeys
            },
        );
    }
    if !layered {
        rows.action("keyboard_shortcuts");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Keyboard shortcuts",
            "Custom key combos (such as Alt+F4) available as one-tap tiles inside the Control Center.",
            |ui, _| {
                let shortcuts = quiet_button(ui, "Change");
                if shortcuts.clicked() {
                    commands.push(Command::Shortcuts);
                }
                links.push(("shortcuts-link", shortcuts.clone()));
                shortcuts
            },
        );
    }
    if rows.tv {
        rows.note(
            super::tv::system_keys_note().to_owned(),
            *ON_SURFACE_VARIANT,
        );
    }
    let tv = rows.tv;
    setting_row(
        ui,
        s,
        rows,
        &["capture_system_keys", "system_keys_fullscreen_only"],
        en("Send system keys"),
        if cfg!(target_os = "macos") {
            en(
                "Command+Q, Command+W and the Command key—and, where macOS allows, Command+Tab, Command+Space and Mission Control—go to the PC while it has your input. They work on this Mac again once you free the mouse or open the Control Center; In full screen sends them only in full screen.",
            )
        } else if cfg!(any(target_os = "ios", target_os = "tvos")) {
            en(
                "Send system shortcuts like Command+W and the Command key to the PC instead of this device. In full screen only captures them when full screen. iOS keeps some system shortcuts (such as Command+Tab) on this device; those cannot be captured.",
            )
        } else if video_driver() == "wayland" {
            en(
                "Send system shortcuts like Alt+Tab and Windows key to the PC instead of this device. In full screen only captures them when full screen. On Wayland the compositor keeps Alt+Tab and the Super key on this desktop; those cannot be captured.",
            )
        } else {
            en(
                "Send system shortcuts like Alt+Tab and Windows key to the PC instead of this device. In full screen only captures them when full screen.",
            )
        },
        |ui, s| {
            let saved =
                SystemKeys::from_saved(s.capture_system_keys, s.system_keys_fullscreen_only);
            // A TV app is always full screen: treat a synced FullScreen choice as Always.
            let current = if tv && saved == SystemKeys::FullScreen {
                SystemKeys::Always
            } else {
                saved
            };
            let mut choice = current;
            let response = Combo::from_id_salt("system-keys")
                .selected_text(tr(system_keys_name(current)))
                .show_ui(ui, |ui| {
                    for each in SystemKeys::ALL {
                        if tv && each == SystemKeys::FullScreen {
                            continue;
                        }
                        ui.selectable_value(&mut choice, each, tr(system_keys_name(each)));
                    }
                })
                .response;
            if choice != current {
                (s.capture_system_keys, s.system_keys_fullscreen_only) = choice.to_saved();
            }
            response
        },
    );
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )) {
        rows.applies(
            !s.swap_macos_modifiers
                || (cfg!(target_os = "macos")
                    && s.macos_command_key == crate::config::MacCommandKey::Ctrl),
            || trf("Not used with {}", &[&tr("Swap Command and Option keys")]),
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["right_alt_as_meta"],
        if cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )) {
            en("Right Option as Windows key")
        } else {
            en("Right Alt as Windows key")
        },
        if cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )) {
            en(
                "Map Right Option to the Windows key. Leave off if you need Right Option for typing special characters.",
            )
        } else {
            en(
                "Map Right Alt to the Windows/Command key. Leave off if you need AltGr for typing special characters.",
            )
        },
        |ui, s| toggle(ui, &mut s.right_alt_as_meta),
    );
    setting_row(
        ui,
        s,
        rows,
        &["work_shortcut_mode"],
        en("Second desktop shortcut routing"),
        en(
            "Smart routes shortcuts like Ctrl+C and Alt+Tab to the remote PC while keeping window and Nightjar shortcuts local. Pick Remote to send almost everything to the PC, or Local to keep desktop shortcuts on this device.",
        ),
        |ui, s| {
            widgets::choice(
                ui,
                "work-shortcut-mode",
                &mut s.work_shortcut_mode,
                crate::config::WorkShortcutMode::ALL,
                |v| tr(v.label()),
            )
        },
    );
    // The PC keyboard is the same for every PC and game, so a layer has no rows for it.
    if !layered {
        setting_row(
            ui,
            s,
            rows,
            &["pc_keyboard_function_keys"],
            en("Show function keys"),
            en(
                "Esc and F1–F12 on the on-screen PC keyboard. When off, the other keys are larger and Esc moves to the number row or beside Ctrl.",
            ),
            |ui, s| toggle(ui, &mut s.pc_keyboard_function_keys),
        );
        setting_row(
            ui,
            s,
            rows,
            &["pc_keyboard_number_row"],
            en("Show number row"),
            en(
                "Numbers and symbols above the letters of the on-screen PC keyboard. When off, the other keys are larger and Backspace moves to the end of the bottom letter row.",
            ),
            |ui, s| toggle(ui, &mut s.pc_keyboard_number_row),
        );
        setting_row(
            ui,
            s,
            rows,
            &["pc_keyboard_navigation_keys"],
            en("Show navigation keys and arrows"),
            en(
                "Arrows, Home, End, Page Up, Page Down and Delete on the on-screen PC keyboard. When off, the other keys are larger.",
            ),
            |ui, s| toggle(ui, &mut s.pc_keyboard_navigation_keys),
        );
    }
    if cfg!(target_os = "macos") {
        mac_command_key_row(ui, s, rows);
    }
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )) {
        if cfg!(target_os = "macos") {
            rows.applies(s.macos_command_key != crate::config::MacCommandKey::Ctrl, || {
                trf("Not used with {}", &[&tr("Command key")])
            });
        }
        setting_row(
            ui,
            s,
            rows,
            &["swap_macos_modifiers"],
            en("Swap Command and Option keys"),
            en(
                "Send Command as Alt and Option as the Windows key so Mac keys match a Windows keyboard. Option as Windows key requires Send system keys.",
            ),
            |ui, s| toggle(ui, &mut s.swap_macos_modifiers),
        );
    }
    if cfg!(target_os = "macos") {
        setting_row(
            ui,
            s,
            rows,
            &["shift_wheel_vertical"],
            en("Keep the mouse wheel vertical with Shift"),
            en(
                "macOS scrolls sideways while Shift is held. Turn on for games that use Shift with the mouse wheel; programs on the PC then decide what Shift and the wheel do.",
            ),
            |ui, s| toggle(ui, &mut s.shift_wheel_vertical),
        );
        setting_row(
            ui,
            s,
            rows,
            &["raw_mouse"],
            en("Ignore the Mac's pointer acceleration"),
            en(
                "macOS moves the pointer further the faster the mouse moves, which makes aiming in a game uneven. Turn on to send the mouse's own motion; the Mac's tracking speed no longer applies then, so set the speed on the PC or in the game.",
            ),
            |ui, s| toggle(ui, &mut s.raw_mouse),
        );
    }

    rows.section(ui, en("Audio"));
    setting_row(
        ui,
        s,
        rows,
        &["audio"],
        "Audio channels",
        "Choose Stereo for headphones or two speakers, or 5.1/7.1/7.1.4 surround if your speakers and PC support it.",
        |ui, s| {
            let current = super::tv::audio_channels(tv, s.audio);
            Combo::from_id_salt("audio")
                .selected_text(audio_name(current))
                .show_ui(ui, |ui| {
                    for channels in [
                        AudioChannels::Stereo,
                        AudioChannels::Surround51,
                        AudioChannels::Surround71,
                    ] {
                        // More than the TV plays is not on its list.
                        if super::tv::audio_channels(tv, channels) == channels
                            && ui
                                .selectable_label(current == channels, audio_name(channels))
                                .clicked()
                        {
                            s.audio = channels;
                        }
                    }
                    if (crate::platform_hooks::hooks().offers_714)(&s.audio_output_device) {
                        ui.selectable_value(
                            &mut s.audio,
                            AudioChannels::Surround714,
                            audio_name(AudioChannels::Surround714),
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
        &["spatial_sound"],
        "Spatial sound",
        "Puts surround sound around you on headphones: this device does it if it can, otherwise your PC. Applies to the next stream.",
        |ui, s| toggle(ui, &mut s.spatial_sound),
    );
    let sound_destination = SoundDestination::from_saved(s.play_audio_on_host, s.mute_audio);
    if sound_destination == SoundDestination::Muted {
        rows.note(tr("Muted").to_owned(), *ON_SURFACE_VARIANT);
    }
    setting_row(
        ui,
        s,
        rows,
        &["play_audio_on_host", "mute_audio"],
        "Where the sound plays",
        "Choose whether game sound plays on this device, on both this device and the PC, or only on the PC. Applies to the next stream.",
        |ui, s| {
            let current = SoundDestination::from_saved(s.play_audio_on_host, s.mute_audio);
            let width = ui.available_width();
            let (picked, responses) = sound_destination_segments(
                ui,
                Id::unique("sound-destination"),
                current,
                tv,
                width,
            );
            if let Some(next) = picked
                && next != current
            {
                (s.play_audio_on_host, s.mute_audio) = next.to_saved();
            }
            let selected = current.segment_index().unwrap_or(0).min(responses.len() - 1);
            responses
                .into_iter()
                .nth(selected)
                .expect("at least one sound destination")
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["microphone"],
        "Microphone forwarding",
        "Send this device's microphone to the PC for voice chat. Toggle mute from the Control Center; requires PC support.",
        |ui, s| toggle(ui, &mut s.microphone),
    );
    rows.when(s.microphone);
    setting_row(
        ui,
        s,
        rows,
        &["mic_input_device"],
        "Microphone device",
        "Choose which microphone is sent to the PC. System default follows your OS input; picking a specific device bypasses system echo cancellation (Windows' Voice Capture DSP and Linux's echo-cancel module), and Nightjar says so in a notice.",
        |ui, s| {
            let devices = (crate::platform_hooks::hooks().audio_recording_devices)();
            let shown = if s.mic_input_device.is_empty() {
                tr("System default").to_owned()
            } else {
                s.mic_input_device.clone()
            };
            Combo::from_id_salt("mic-input-device")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut s.mic_input_device,
                        String::new(),
                        tr("System default"),
                    );
                    if !s.mic_input_device.is_empty()
                        && !devices.iter().any(|name| name == &s.mic_input_device)
                    {
                        let saved = s.mic_input_device.clone();
                        let label = trf("{} (disconnected)", &[&saved]);
                        ui.selectable_value(&mut s.mic_input_device, saved, label);
                    }
                    for name in devices {
                        ui.selectable_value(&mut s.mic_input_device, name.clone(), name);
                    }
                })
                .response
        },
    );
    if cfg!(target_os = "macos") {
        let channels =
            (crate::platform_hooks::hooks().audio_recording_channels)(&s.mic_input_device);
        mac_mic_channel_row(ui, s, rows, &channels);
    }
    if rows.ios {
        setting_row(
            ui,
            s,
            rows,
            &["mic_allow_bluetooth"],
            "Allow Bluetooth microphone",
            "Allow Bluetooth headsets (HFP) for microphone input. Turn off to keep high-quality Bluetooth stereo audio and use the built-in mic.",
            |ui, s| toggle(ui, &mut s.mic_allow_bluetooth),
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["mic_echo_cancel"],
        "Echo cancellation",
        "Prevents stream audio from echoing back into your microphone. Automatic turns off for headphones; pick On if echo persists.",
        |ui, s| {
            widgets::choice(
                ui,
                "mic-echo-cancel",
                &mut s.mic_echo_cancel,
                crate::config::MicEcho::ALL,
                |v| tr(v.label()),
            )
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["mic_noise_suppression"],
        "Noise suppression",
        "Reduces steady background noise like fans from your microphone (~7 ms delay).",
        |ui, s| toggle(ui, &mut s.mic_noise_suppression),
    );
    setting_row(
        ui,
        s,
        rows,
        &["mic_auto_gain"],
        "Automatic gain",
        "Automatically evens out microphone volume if your voice sounds too quiet or too loud.",
        |ui, s| toggle(ui, &mut s.mic_auto_gain),
    );
    setting_row(
        ui,
        s,
        rows,
        &["mic_gain"],
        "Microphone gain",
        "Adjusts microphone volume before sending to the PC.",
        |ui, s| {
            let step = f64::from(crate::config::MIC_GAIN_STEP);
            slider(
                ui,
                &mut s.mic_gain,
                crate::config::MIC_GAIN,
                step,
                percent,
                |rail| rail.step_by(step),
                |field| field.suffix("%"),
            )
        },
    );
    rows.always();
    if rows.ios {
        rows.group(en("Audio-to-haptics"));
        setting_row(
            ui,
            s,
            rows,
            &["audio_haptics"],
            "Audio-to-haptics",
            "Synthesize live tactile feedback from game audio when real game rumble is not active.",
            |ui, s| toggle(ui, &mut s.audio_haptics),
        );
        rows.when(s.audio_haptics);
        setting_row(
            ui,
            s,
            rows,
            &["audio_haptics_scene"],
            "Haptics mode",
            "Auto adapts between explosions and rhythm; Game emphasizes bass impacts; Music emphasizes beats.",
            |ui, s| {
                use nightjar_policy::audio_haptics::SceneMode as S;
                widgets::choice(
                    ui,
                    "audio-haptics-scene",
                    &mut s.audio_haptics_scene,
                    S::ALL,
                    |v| tr(super::ios::audio_haptics_scene_name(v)),
                )
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["audio_haptics_target"],
            "Haptics output",
            "Choose whether audio-to-haptics plays on this device, connected controllers, or both.",
            |ui, s| {
                use nightjar_policy::audio_haptics::OutputTarget as T;
                widgets::choice(
                    ui,
                    "audio-haptics-target",
                    &mut s.audio_haptics_target,
                    T::ALL,
                    |v| tr(super::ios::audio_haptics_target_name(v)),
                )
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["audio_haptics_intensity"],
            "Haptics intensity",
            "Strength of audio-derived vibration.",
            |ui, s| {
                slider(
                    ui,
                    &mut s.audio_haptics_intensity,
                    10..=200,
                    10.0,
                    percent,
                    |rail| rail.step_by(10.0),
                    |field| field.suffix("%"),
                )
            },
        );
        rows.always();
    }
    setting_row(
        ui,
        s,
        rows,
        &["audio_output_device"],
        "Audio output device",
        "Choose which speaker or headset plays stream audio. System default follows your OS audio output.",
        |ui, s| {
            let devices = (crate::platform_hooks::hooks().audio_playback_devices)();
            let shown = if s.audio_output_device.is_empty() {
                tr("System default").to_owned()
            } else {
                s.audio_output_device.clone()
            };
            Combo::from_id_salt("audio-output-device")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut s.audio_output_device,
                        String::new(),
                        tr("System default"),
                    );
                    if !s.audio_output_device.is_empty()
                        && !devices.iter().any(|name| name == &s.audio_output_device)
                    {
                        let saved = s.audio_output_device.clone();
                        let label = trf("{} (disconnected)", &[&saved]);
                        ui.selectable_value(&mut s.audio_output_device, saved, label);
                    }
                    for name in devices {
                        ui.selectable_value(&mut s.audio_output_device, name.clone(), name);
                    }
                })
                .response
        },
    );
    let silent_label = tr(sound_destination_name(SoundDestination::from_saved(
        s.play_audio_on_host,
        s.mute_audio,
    )));
    rows.applies(!s.mute_audio, || not_used_with(silent_label));
    setting_row(
        ui,
        s,
        rows,
        &["mute_on_focus_loss"],
        "Mute in background",
        "Silences the stream while another app or window is in front; the sound comes back when you return. Turn on if you keep a stream running while you do something else.",
        |ui, s| toggle(ui, &mut s.mute_on_focus_loss),
    );
    setting_row(
        ui,
        s,
        rows,
        &["audio_passthrough"],
        "Audio passthrough",
        "Receive uncompressed PCM audio from the PC (~1.5 Mbps stereo, up to 6 Mbps for 7.1). Leave off on slow networks; requires PC support.",
        |ui, s| toggle(ui, &mut s.audio_passthrough),
    );
    #[cfg(target_os = "linux")]
    {
        use crate::config::{AudioChannels, SoundQuality, SoundQualityStatus};
        let hires_offered = ctx.hires_offered;
        let hires_status = ctx.sound_quality_status;
        let reason = if !hires_offered {
            Some(tr("Not offered by this PC"))
        } else if s.mute_audio {
            Some(tr("Not used with Mute audio"))
        } else if s.audio != AudioChannels::Stereo {
            Some(tr("For stereo sound"))
        } else {
            None
        };
        let description = "Higher rates send the PC's sound unchanged, for stereo and a good DAC. Needs up to 15 Mbps.";
        let enabled = reason.is_none();
        setting_row(
            ui,
            s,
            rows,
            &["sound_quality"],
            "Sound quality",
            description,
            |ui, s| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some(why) = reason {
                        ui.label(
                            egui::RichText::new(why)
                                .size(12.0)
                                .color(*ON_SURFACE_VARIANT),
                        );
                    } else if let Some(status) =
                        hires_status.filter(|_| s.sound_quality != SoundQuality::Standard)
                    {
                        let (fg, bg) = match status {
                            SoundQualityStatus::Exact => (*OK, OK.linear_multiply(0.16)),
                            SoundQualityStatus::Converted => (*WARN, WARN.linear_multiply(0.16)),
                        };
                        let text = ui.painter().layout_no_wrap(
                            tr(status.label()).to_owned(),
                            egui::FontId::proportional(12.0),
                            fg,
                        );
                        let pill_size = egui::vec2(text.size().x + 18.0, 22.0);
                        let (rect, _) = ui.allocate_exact_size(pill_size, egui::Sense::hover());
                        ui.painter().rect(
                            rect,
                            egui::CornerRadius::same(11),
                            bg,
                            egui::Stroke::new(1.0, fg.linear_multiply(0.45)),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().galley(
                            egui::pos2(
                                rect.center().x - text.size().x * 0.5,
                                rect.center().y - text.size().y * 0.5,
                            ),
                            text,
                            fg,
                        );
                    }
                    ui.add_enabled_ui(enabled, |ui| {
                        widgets::choice(
                            ui,
                            "sound-quality",
                            &mut s.sound_quality,
                            SoundQuality::ALL,
                            |v| tr(v.label()),
                        )
                    })
                    .inner
                })
                .inner
            },
        );
    }
    rows.applies(!s.mute_audio, || not_used_with(silent_label));
    setting_row(
        ui,
        s,
        rows,
        &["sound_buffer"],
        "Sound buffer",
        "Leave on Automatic. If sound still crackles, try 40 ms, then more. A larger buffer delays the sound. Applies to the next stream.",
        |ui, s| {
            use nightjar_policy::audio_reserve::SoundBuffer;
            widgets::choice(
                ui,
                "sound-buffer",
                &mut s.sound_buffer,
                SoundBuffer::ALL,
                super::rows::sound_buffer_name,
            )
        },
    );
    if (crate::platform_hooks::hooks().sound_period)() {
        rows.applies(!s.mute_audio, || not_used_with(silent_label));
        setting_row(
            ui,
            s,
            rows,
            &["sound_period"],
            "Sound output delay",
            "Short brings the sound about 5 ms sooner. Normal helps if it crackles. Automatic picks what suits this system. Applies to the next stream.",
            |ui, s| {
                widgets::choice(
                    ui,
                    "sound-period",
                    &mut s.sound_period,
                    crate::config::SoundPeriod::ALL,
                    |v| tr(v.label()),
                )
            },
        );
    }

    rows.section(ui, en("Streaming"));
    let modes = super::tv::overlay_modes(tv);
    let overlay_row = setting_row(
        ui,
        s,
        rows,
        &["overlay", "overlay_mode"],
        "Performance overlay",
        if modes.len() > 1 {
            en("Compact shows fps, ping and packet loss. Statistics and Debug show more detail.")
        } else {
            en("Shows live stream stats, such as frame rate, ping and lost frames, over the game.")
        },
        |ui, s| {
            let current = super::tv::overlay_mode(tv, s.overlay_mode);
            let shown = if s.overlay {
                tr(current.label())
            } else {
                tr("Off")
            };
            Combo::from_id_salt("overlay-mode")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui.selectable_label(!s.overlay, tr("Off")).clicked() {
                        s.overlay = false;
                    }
                    for &mode in modes {
                        if ui
                            .selectable_label(s.overlay && current == mode, tr(mode.label()))
                            .clicked()
                        {
                            (s.overlay, s.overlay_mode) = (true, mode);
                        }
                    }
                })
                .response
        },
    );
    if overlay_row.is_some() && s.overlay && !tv && !cfg!(target_os = "ios") {
        super::super::stream_hud::preview(ui, s, ctx.ui_zoom);
    }
    // A PC's own page tests that PC; the main settings test the paired one chosen. Every
    // paired PC has ping, jitter and loss; the speed where it has a test (`network_test`).
    if let Some(pc) = network_test_pc(connection_pcs, *test_pc) {
        rows.action("connection_test");
        rows.room(if connection_pcs.len() > 1 {
            TEST_PC_W
        } else {
            0.0
        });
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Connection test",
            "Tests network latency, jitter, packet loss, and download speed to your PC.",
            |ui, _| {
                let action = if pc.reach == Reach::Online {
                    let button = quiet_button(ui, "Test");
                    if button.clicked() {
                        commands.push(Command::NetworkTest {
                            host: pc.id,
                            calibrate: false,
                        });
                    }
                    links.push((CONNECTION_TEST_LINK, button.clone()));
                    button
                } else {
                    offline(ui)
                };
                if connection_pcs.len() > 1 {
                    test_pc_choice(ui, "speed-test-pc", connection_pcs, pc, test_pc);
                }
                action
            },
        );
    }
    super::tv::rooted_rows(ui, s, rows);
    if rows.commands_offered {
        rows.group(en("Commands"));
        let command_field = |ui: &mut Ui, id: Id, value: &mut String| {
            ui.scope(|ui| {
                ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1.0, *OUTLINE_VARIANT);
                ui.add(
                    egui::TextEdit::singleline(value)
                        .id(id)
                        .desired_width(ui.available_width().min(320.0))
                        .char_limit(nightjar_policy::client_commands::MAX_COMMAND_CHARS)
                        .font(regular(text::BODY))
                        .hint_text(tr("Not set")),
                )
            })
            .inner
        };
        setting_row(
            ui,
            s,
            rows,
            &["client_command_start"],
            "Start command",
            "Runs on this computer just before the stream starts, as typed, with your own rights. It only delays the launch when Wait until finished is on, and a failure never stops the stream.",
            |ui, s| {
                command_field(
                    ui,
                    Id::unique("client command start"),
                    &mut s.client_command_start,
                )
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["client_command_end"],
            "End command",
            "Runs on this computer when the stream ends for good, including after a failed start. Reconnects and resolution changes do not run it; if Nightjar crashes, it runs at the next start.",
            |ui, s| {
                command_field(
                    ui,
                    Id::unique("client command end"),
                    &mut s.client_command_end,
                )
            },
        );
        rows.applies(!s.client_command_start.trim().is_empty(), || {
            trf("Not used without {}", &[&tr("Start command")])
        });
        setting_row(
            ui,
            s,
            rows,
            &["client_command_wait"],
            "Wait until finished",
            "Waits up to 10 seconds for the start command before starting the game, off by default. A command still running after that keeps running.",
            |ui, s| toggle(ui, &mut s.client_command_wait),
        );
    }
    rows.group(en("Connection"));
    setting_row(
        ui,
        s,
        rows,
        &["auto_reconnect"],
        "Auto-reconnect",
        "Automatically reconnects to your running game if the connection drops (up to 5 tries per minute).",
        |ui, s| toggle(ui, &mut s.auto_reconnect),
    );
    setting_row(
        ui,
        s,
        rows,
        &["client_roaming", "roaming_metered"],
        "Seamless network roaming",
        "Keeps streams alive when switching networks instead of dropping. Any network also roams onto mobile data; requires PC support.",
        |ui, s| {
            let current = Roaming::from_saved(s.client_roaming, s.roaming_metered);
            let mut choice = current;
            let response = widgets::choice(ui, "roaming", &mut choice, Roaming::ALL, |v| {
                tr(roaming_name(v))
            });
            if choice != current {
                (s.client_roaming, s.roaming_metered) = choice.to_saved();
            }
            response
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["network_grace_ms"],
        "Network dropout timeout",
        "How long to wait during a network outage before ending the stream. Raise if brief drops disconnect you; the PC timeout must match.",
        |ui, s| {
            use nightjar_policy::recovery::{NETWORK_GRACE_CHOICES_S, network_grace_choice_s};
            let current = network_grace_choice_s(s.network_grace_ms);
            // Off keeps a value that is already off; another choice is off at the default.
            let off_ms = if current == 0 {
                s.network_grace_ms
            } else {
                Settings::default().network_grace_ms
            };
            Combo::from_id_salt("network-grace")
                .selected_text(network_grace_name(current))
                .show_ui(ui, |ui| {
                    for seconds in NETWORK_GRACE_CHOICES_S {
                        if ui
                            .selectable_label(current == seconds, network_grace_name(seconds))
                            .clicked()
                        {
                            s.network_grace_ms = if seconds == 0 { off_ms } else { seconds * 1000 };
                        }
                    }
                })
                .response
        },
    );
    // Only a PC that offers more than stock packets can use jumbo frames; on the main
    // settings, one saved PC that does is enough to show the row.
    rows.when(jumbo_offered);
    setting_row(
        ui,
        s,
        rows,
        &["jumbo_frames"],
        "Jumbo frames (9000-byte)",
        "Uses larger 9000-byte packets on wired networks configured for jumbo frames. Adds a brief startup check; falls back automatically if unsupported.",
        |ui, s| toggle(ui, &mut s.jumbo_frames),
    );
    rows.always();
    setting_row(
        ui,
        s,
        rows,
        &["wifi_keepawake"],
        "Keep Wi-Fi awake",
        "Prevents Wi-Fi power saving from batching video frames into stutters by filling quiet gaps with tiny packets. Slightly increases Wi-Fi battery use; requires PC support.",
        |ui, s| toggle(ui, &mut s.wifi_keepawake),
    );
    // webOS polls all PCs with the device preference, even when older settings
    // contain a per-PC override. The other launchers support per-PC control.
    rows.when(!layered || !rows.tv || rows.apple_tv);
    setting_row(
        ui,
        s,
        rows,
        &["internet_play"],
        "Play over the internet",
        "Connect to your PC from outside your home network without port forwarding.",
        |ui, s| toggle(ui, &mut s.internet_play),
    );
    rows.always();
    if !layered {
        super::private_networks::show(ui, s, rows);
    }
    setting_row(
        ui,
        s,
        rows,
        &["wake_on_lan"],
        "Wake-on-LAN",
        "Allows Nightjar to send Wake-on-LAN packets to wake sleeping PCs. Turn off to prevent all Wake-on-LAN packets.",
        |ui, s| toggle(ui, &mut s.wake_on_lan),
    );
    setting_row(
        ui,
        s,
        rows,
        &["hide_connection_warnings"],
        "Hide connection warnings",
        "Hides notices during a stream, such as a poor connection or a setting this stream could not use. Turn off to see them when something looks or sounds wrong.",
        |ui, s| toggle(ui, &mut s.hide_connection_warnings),
    );
    setting_row(
        ui,
        s,
        rows,
        &["stream_tips"],
        "Stream tips",
        "Nightjar can apply tips to settings on Auto and offer Undo on Home. You decide whether to apply other tips. Measurements stay on this device and are deleted when you turn this off.",
        |ui, s| toggle(ui, &mut s.stream_tips),
    );
    rows.group("");
    // The second screen's Control Center can show the overlay without saving it.
    rows.applies(s.overlay || s.dual_screen, || {
        trf("Not used without {}", &[&tr("Performance overlay")])
    });
    setting_row(
        ui,
        s,
        rows,
        &["overlay_position"],
        "Overlay position",
        "Screen corner for the performance overlay.",
        |ui, s| {
            widgets::choice(
                ui,
                "overlay-position",
                &mut s.overlay_position,
                crate::config::OverlayCorner::ALL,
                |v| tr(v.label()),
            )
        },
    );
    rows.applies(s.overlay || s.dual_screen, || {
        trf("Not used without {}", &[&tr("Performance overlay")])
    });
    setting_row(
        ui,
        s,
        rows,
        &["overlay_size"],
        "Overlay size",
        "Automatic keeps it small but readable. Choose a larger size if you sit farther away.",
        |ui, s| {
            let on = crate::ui::viewport_scale::overlay_size_here(ui.ctx(), tv);
            let list = Combo::from_id_salt("overlay-size");
            overlay_size_list(ui, list, &mut s.overlay_size, on)
        },
    );
    rows.applies(s.overlay || s.dual_screen, || {
        trf("Not used without {}", &[&tr("Performance overlay")])
    });
    setting_row(
        ui,
        s,
        rows,
        &["overlay_panel_opacity"],
        "Overlay opacity",
        "Lower it to see more of the game through the overlay and soften it on OLED screens; text gets harder to read over bright scenes. At 100% nothing shines through.",
        |ui, s| {
            slider(
                ui,
                &mut s.overlay_panel_opacity,
                nightjar_policy::overlay::OPACITY,
                5.0,
                percent,
                |rail| rail.step_by(5.0),
                |field| field.suffix("%"),
            )
        },
    );
    rows.always();
    let compact =
        super::tv::overlay_mode(rows.tv, s.overlay_mode) == crate::config::OverlayMode::Compact;
    let (shown, used, mode) = (
        s.overlay,
        s.overlay && compact || s.dual_screen,
        s.overlay_mode,
    );
    let unused = move || {
        if shown {
            not_used_with(tr(mode.label()))
        } else {
            trf("Not used without {}", &[&tr("Performance overlay")])
        }
    };
    rows.applies(used, unused);
    setting_row(
        ui,
        s,
        rows,
        &["compact_overlay_metrics"],
        "Visible metrics",
        "What the compact performance overlay shows. More values explain more but cover more of the game.",
        |ui, s| overlay_metrics_list(ui, "overlay-metrics", None, &mut s.compact_overlay_metrics),
    );
    rows.applies(used, unused);
    setting_row(
        ui,
        s,
        rows,
        &["compact_overlay_device_info"],
        "Battery and clock in compact overlay",
        "Display battery percentage and local time inside the compact performance overlay.",
        |ui, s| toggle(ui, &mut s.compact_overlay_device_info),
    );
    rows.always();
    setting_row(
        ui,
        s,
        rows,
        &["floating_stream_button"],
        "On-screen menu button",
        "Puts a round button over the stream. Press it to open the Control Center; drag it to move it. It hides while a game has the mouse or another window is in front.",
        |ui, s| toggle(ui, &mut s.floating_stream_button),
    );
    setting_row(
        ui,
        s,
        rows,
        &["dual_screen"],
        "Dual screen mode",
        "Mirror the stream onto a connected second screen (audio and controllers stay on the main screen). Requires PC support.",
        |ui, s| toggle(ui, &mut s.dual_screen),
    );
    rows.applies(s.dual_screen, || {
        trf("Not used without {}", &[&tr("Dual screen mode")])
    });
    let own_size = tr("Second screen’s own size");
    setting_row(
        ui,
        s,
        rows,
        &["second_screen_width", "second_screen_height"],
        "Second screen resolution",
        "Video resolution sent to the second screen.",
        |ui, s| {
            let shown = if s.second_screen_width == 0 {
                own_size.to_owned()
            } else {
                trf(
                    "{} × {}",
                    &[&s.second_screen_width, &s.second_screen_height],
                )
            };
            Combo::from_id_salt("second-screen-resolution")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    let mut v = (s.second_screen_width, s.second_screen_height);
                    ui.selectable_value(&mut v, (0, 0), own_size);
                    for (w, h) in SECOND_SCREEN_RESOLUTIONS {
                        ui.selectable_value(&mut v, (w, h), format!("{w} × {h}"));
                    }
                    (s.second_screen_width, s.second_screen_height) = v;
                })
                .response
        },
    );
    rows.always();
    // A game's menu reads it from the main settings.
    if !layered {
        setting_row(
            ui,
            s,
            rows,
            &["input_only_any_host"],
            "Input-only on any PC",
            "Allows input-only sessions on PCs that lack native Remote Input by using a tiny (<1 Mbps) background stream.",
            |ui, s| toggle(ui, &mut s.input_only_any_host),
        );
        draw_wake_relay_row(ui, s, rows, ctx.wake_relay, commands);
    }

    if !layered {
        rows.section(ui, en("App"));
        setting_row(
            ui,
            s,
            rows,
            &["theme"],
            "Theme",
            "Choose app appearance: System matches your OS, Light stays bright, Dark uses dark surfaces, and OLED black uses pure black.",
            |ui, s| {
                widgets::choice(ui, "theme", &mut s.theme, crate::config::Theme::ALL, |v| {
                    tr(v.label())
                })
            },
        );
        rows.action("plugins");
        setting_row(
            ui,
            s,
            rows,
            &[],
            crate::ui::plugins::TITLE,
            nightjar_desktop_config::plugin_text::SUBTITLE,
            |ui, _| {
                let button = quiet_button(ui, "Open");
                if button.clicked() {
                    open_page = Some(Screen::Plugins);
                }
                links.push(("plugins-link", button.clone()));
                button
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["language"],
            "Language",
            "Display language for Nightjar menus.",
            |ui, s| {
                Combo::from_id_salt("language")
                    .selected_text(drawable_language_name(ui, s.language))
                    .show_ui(ui, |ui| {
                        for language in Language::ALL {
                            ui.selectable_value(
                                &mut s.language,
                                language,
                                drawable_language_name(ui, language),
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
            &["open_on_start", "console_home"],
            "Startup screen",
            en(
                "Choose what opens at launch: Home, PC list, or a cancelable 3-second countdown to launch your last or favorite game.",
            ),
            |ui, s| {
                let current = start_screen(s);
                let mut choice = current;
                let name = |screen: StartScreen| start_screen_name(screen, open_game.as_deref());
                let response = Combo::from_id_salt("open-on-start")
                    .selected_text(name(current))
                    .show_ui(ui, |ui| {
                        // A chosen game is on the list once a game was chosen.
                        for each in StartScreen::ALL.into_iter().filter(|each| match each {
                            StartScreen::Home | StartScreen::Pcs | StartScreen::Last => true,
                            StartScreen::Chosen => {
                                open_game.is_some() || current == StartScreen::Chosen
                            }
                        }) {
                            ui.selectable_value(&mut choice, each, name(each));
                        }
                    })
                    .response;
                if choice != current {
                    set_start_screen(s, choice);
                }
                response
            },
        );
        rows.action("help");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Help",
            "Setup guide, pairing instructions, and common fixes.",
            |ui, _| {
                let button = quiet_button(ui, "Open help");
                open_help = button.clicked();
                button
            },
        );
        rows.action("report_problem");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Report a problem",
            "Save a diagnostic bundle with personal details stripped.",
            |ui, _| {
                let button = quiet_button(ui, "Save report");
                if button.clicked() {
                    commands.push(Command::ReportProblem);
                }
                button
            },
        );
        let self_updates = (crate::platform_hooks::hooks().self_update_checks)();
        if self_updates {
            if let Some((status_text, warn)) =
                super::super::about::update_status_line(ctx.update_status)
            {
                rows.note(status_text, if warn { *WARN } else { *ON_SURFACE_VARIANT });
            }
            rows.action("check_updates_now");
            setting_row(
                ui,
                s,
                rows,
                &[],
                "Check for updates now",
                "Check immediately for a newer Nightjar release.",
                |ui, _| {
                    let checking = matches!(ctx.update_status, UpdateCheckStatus::Checking);
                    let label = if checking {
                        en("Checking…")
                    } else {
                        en("Check now")
                    };
                    let button = ui
                        .add_enabled_ui(!checking, |ui| quiet_button(ui, label))
                        .inner;
                    if button.clicked() {
                        commands.push(Command::CheckUpdatesNow);
                    }
                    button
                },
            );
        }
        setting_row(
            ui,
            s,
            rows,
            &["quick_resume"],
            "Quick resume",
            "Jump straight back into a running game when selecting a PC, skipping the game list. Open the library from the PC menu if needed.",
            |ui, s| toggle(ui, &mut s.quick_resume),
        );
        setting_row(
            ui,
            s,
            rows,
            &["ui_sounds"],
            "Interface sounds",
            "Play subtle sounds when moving focus, confirming, or opening menus. Automatically muted while a stream is running.",
            |ui, s| toggle(ui, &mut s.ui_sounds),
        );
        rows.action("pin_lock");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "PIN lock",
            "Require a PIN to open Nightjar or start a stream.",
            |ui, _| {
                let set = ctx.pin.as_ref().is_some_and(|p| p.store.has_pin());
                let button = quiet_button(
                    ui,
                    if set {
                        en("Change PIN lock")
                    } else {
                        en("Set up")
                    },
                );
                if button.clicked()
                    && let Some(pin) = ctx.pin.as_mut()
                {
                    pin.open_settings();
                }
                button
            },
        );
        rows.action("backup_and_sync");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Save a backup",
            "To move to another computer: settings, PCs, profiles and shortcuts in one file, protected by a password.",
            |ui, _| {
                let button = quiet_button(ui, "Save backup");
                if button.clicked() {
                    commands.push(Command::Backup);
                }
                button
            },
        );
        rows.action("backup_restore");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Restore a backup",
            "Brings over what Nightjar saved on another Windows, Linux or Mac computer. Backups from Android don’t fit here.",
            |ui, _| {
                let button = quiet_button(ui, "Choose file");
                if button.clicked() {
                    commands.push(Command::ChooseBackup);
                }
                button
            },
        );
        if self_updates {
            setting_row(
                ui,
                s,
                rows,
                &["check_updates"],
                "Check for updates automatically",
                "Check for updates automatically at startup without installing anything on its own.",
                |ui, s| toggle(ui, &mut s.check_updates),
            );
            setting_row(
                ui,
                s,
                rows,
                &["beta_releases"],
                "Beta releases",
                "Get new versions sooner. They can have bugs.",
                |ui, s| toggle(ui, &mut s.beta_releases),
            );
        }
        if let Some(on) = ctx.sign_in {
            rows.action("sign_in");
            setting_row(
                ui,
                s,
                rows,
                &[],
                "Launch at sign-in",
                "Start Nightjar automatically when you sign in to your computer.",
                |ui, _| {
                    let mut wanted = on;
                    let response = toggle(ui, &mut wanted);
                    if wanted != on {
                        commands.push(Command::SetSignIn(wanted));
                    }
                    response
                },
            );
        }
        setting_row(
            ui,
            s,
            rows,
            &["windowed_launcher"],
            "Windowed launcher",
            "Keep Nightjar menus in a regular window even when streams use Fullscreen or Borderless. Handy for moving Nightjar between monitors.",
            |ui, s| toggle(ui, &mut s.windowed_launcher),
        );
        setting_row(
            ui,
            s,
            rows,
            &["minimize_to_tray"],
            "Minimize to system tray",
            "Hides Nightjar to the system tray when closing the window instead of quitting, keeping the LAN wake relay running in the background. Use Quit in the tray menu to exit. On Linux desktops with no tray watcher (org.kde.StatusNotifierWatcher), closing quits instead — there would be no icon to reopen from.",
            |ui, s| toggle(ui, &mut s.minimize_to_tray),
        );
        // Home's card size, which a PC's library and All games follow too: Small or Medium.
        setting_row(
            ui,
            s,
            rows,
            &["home_card_size"],
            "Compact game grid",
            "Show smaller cover art to fit more games on screen.",
            |ui, s| {
                let mut small = s.home_card_size == crate::config::CardSize::Small;
                let response = toggle(ui, &mut small);
                if small != (s.home_card_size == crate::config::CardSize::Small) {
                    s.home_card_size = if small {
                        crate::config::CardSize::Small
                    } else {
                        crate::config::CardSize::Medium
                    };
                }
                response
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["home_artwork"],
            "Home artwork",
            "Show featured game artwork behind Home. Turn it off for a plain background; tile covers and game pages stay unchanged.",
            |ui, s| toggle(ui, &mut s.home_artwork),
        );
        setting_row(
            ui,
            s,
            rows,
            &["games_outside"],
            "Show games outside Nightjar",
            if cfg!(target_os = "tvos") {
                en(
                    "The games you played last show at the top of the Home Screen while Nightjar is selected in the top row. Selecting one opens its page. Their names and covers stay on this device.",
                )
            } else {
                en(
                    "Your PCs’ games appear in this device’s own search, where a tap opens its page. Their names stay on this device. A PIN lock turns this off.",
                )
            },
            |ui, s| toggle(ui, &mut s.games_outside),
        );
        // iPhone Duo only: folded, the bar fills the strip beside the camera and has no choice of side.
        if crate::ui::safe_area::duo(ui.ctx()).is_some() {
            setting_row(
                ui,
                s,
                rows,
                &["duo_rail_right"],
                "Side bar position",
                "Which side of the open screen the side bar stands on. Folded, it stays beside the camera.",
                |ui, s| {
                    // Both choices in the open, sized as the page's other buttons: no list to
                    // open over the row above.
                    let gap = crate::theme::plugin_metrics::gap(space::S);
                    let words = |name: &str| {
                        ui.painter()
                            .layout_no_wrap(
                                name.to_owned(),
                                semibold(Size::CONTROL.font),
                                *ON_SURFACE,
                            )
                            .size()
                            .x
                    };
                    let width = (words(tr("Left")).max(words(tr("Right")))
                        + 2.0 * Size::CONTROL.pad)
                        .ceil();
                    let row = ui.allocate_ui_with_layout(
                        vec2(2.0 * width + gap, Size::CONTROL.height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            let mut side = |ui: &mut Ui, name: &str, right: bool| {
                                let chosen = s.duo_rail_right == right;
                                let tone = if chosen { Tone::Selected } else { Tone::Quiet };
                                let mut response = button_at_least(
                                    ui,
                                    None,
                                    None,
                                    name,
                                    None,
                                    tone,
                                    Size::CONTROL,
                                    width,
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::RadioButton,
                                        true,
                                        chosen,
                                        name,
                                    )
                                });
                                if response.clicked() && !chosen {
                                    s.duo_rail_right = right;
                                    response.mark_changed();
                                }
                                response
                            };
                            side(ui, tr("Left"), false).union(side(ui, tr("Right"), true))
                        },
                    );
                    row.response.union(row.inner)
                },
            );
        }
        setting_row(
            ui,
            s,
            rows,
            &["show_debug_settings"],
            "Show debug settings",
            "Reveal the Debug section for troubleshooting and benchmarking. Any changed Debug setting stays visible even when off.",
            |ui, s| toggle(ui, &mut s.show_debug_settings),
        );
        rows.action("about_app");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "About",
            "App version, open-source licenses, and credits.",
            |ui, _| {
                let button = quiet_button(ui, "Open");
                if button.clicked() {
                    open_page = Some(Screen::About);
                }
                links.push(("about-link", button.clone()));
                button
            },
        );
        rows.action("logs");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Logs",
            "Open the folder containing Nightjar's log files.",
            |ui, _| {
                let button = quiet_button(ui, "Open logs folder");
                if button.clicked() {
                    commands.push(Command::OpenLogs);
                }
                button
            },
        );
        let reset_label = if *confirm_reset {
            rows.note(tr("Every setting on this page goes back to its default. Your language, PCs, games, profiles, PIN lock, controller buttons, shortcuts and anything not on this page stay as they are. This can’t be undone.").to_owned(), *WARN);
            en("Reset all settings?")
        } else {
            en("Reset all settings")
        };
        rows.action("reset_all");
        setting_row(
            ui,
            s,
            rows,
            &[],
            reset_label,
            "Reset all settings to defaults. Paired PCs, games, profiles, and language are kept.",
            |ui, _| {
                let (button, applied) = widgets::reset_actions(
                    ui,
                    ctx.screen,
                    confirm_reset,
                    en("Reset all…"),
                    en("Reset all"),
                );
                reset_all = applied;
                button
            },
        );
        rows.group(en("Accessibility"));
        setting_row(
            ui,
            s,
            rows,
            &["ui_zoom"],
            "Interface scale",
            "Scale menu text and buttons without affecting stream video. Auto adapts to your screen resolution.",
            |ui, s| {
                let name = |zoom: u32| {
                    if zoom == 0 {
                        tr("Auto (follows the screen)").to_owned()
                    } else {
                        format!("{}%", crate::config::nearest_zoom(zoom))
                    }
                };
                let window = crate::ui::window_size(ui.ctx());
                let chosen = crate::config::nearest_zoom(s.ui_zoom);
                let shown = crate::ui::viewport_scale::fitted(chosen, || window);
                Combo::from_id_salt("ui-zoom")
                    .selected_text(if shown == chosen {
                        name(s.ui_zoom)
                    } else {
                        trf("{0}%, here {1}%", &[&chosen, &shown])
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.ui_zoom, 0, name(0));
                        let offered = |step: &u32| crate::ui::viewport_scale::offers(*step, window);
                        for step in UI_ZOOM_STEPS.into_iter().filter(offered) {
                            ui.selectable_value(&mut s.ui_zoom, step, name(step));
                        }
                    })
                    .response
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["high_contrast"],
            "High contrast",
            "Pure black backgrounds, higher text contrast, and thicker focus outlines.",
            |ui, s| toggle(ui, &mut s.high_contrast),
        );
        setting_row(
            ui,
            s,
            rows,
            &["reduce_motion"],
            "Reduce motion",
            "Disable menu animations and transitions, or follow your system preference.",
            |ui, s| {
                widgets::choice(
                    ui,
                    "reduce-motion",
                    &mut s.reduce_motion,
                    [
                        ReduceMotion::System,
                        ReduceMotion::Reduce,
                        ReduceMotion::Full,
                    ],
                    reduce_motion_name,
                )
            },
        );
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
                parts.push(trf(
                    "Not enrolled yet: {} PCs refused this relay.",
                    &[&status.refused],
                ));
            }
        } else {
            parts.push(
                tr("Waiting for a paired PC on this network to allow away wake relays.").to_owned(),
            );
        }
        if let Some(last) = &status.last_wake {
            parts.push(trf("Last wake: {}.", &[&last]));
        }
        if status.hard_to_reach {
            warn = true;
            parts.push(
                tr("Devices on mobile data may not reach this relay through your router. Turning on IPv6 in the router can help.")
                    .to_owned(),
            );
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
        return Some((
            tr("Off (enrollments kept for next start).").to_owned(),
            false,
        ));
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
            ui.label(
                RichText::new(tr("Wake relay actions"))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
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
