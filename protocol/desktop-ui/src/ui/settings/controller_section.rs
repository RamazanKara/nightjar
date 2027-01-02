//! The Controller section, the controller editor: every controller setting in one place. Its main rows
//! (Controllers, the buttons page and its test, the dead zones and vibration), then the
//! Controller shortcuts, Controllers, Control Center and USB groups. The rows of the part chosen on the
//! controller's picture stand right under it (`controller_card`), the others below. Android's
//! Controller section shows the same rows (`StreamSettings.SECTIONS`, "controller") directly in the
//! top-level settings rail.

use super::*;

pub(in crate::ui) fn studio_labels() -> crate::ui::controller_studio::Labels<'static> {
    crate::ui::controller_studio::Labels {
        title: tr("Controller Studio"),
        stick_response: tr("Stick response"),
        stick_deadzone: tr("Stick dead zone"),
        trigger_deadzone: tr("Trigger dead zone"),
        motion: tr("Motion"),
        touchpad: tr("Touchpad input"),
        vibration: tr("Vibration"),
    }
}

/// The section while it is open: the controller with the chosen part's rows, then all the others. A
/// search and "Customized only" list every row once, in the section's order.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_controller_section(
    ui: &mut Ui,
    hosts: &Hosts,
    screen: Screen,
    pads: &crate::pads_view::PadsView,
    pad_rumble_support: &std::collections::BTreeMap<String, bool>,
    open: &str,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    layered: bool,
    layers: &crate::controller_layers::MappingLayers,
    links: &mut Vec<(&'static str, Response)>,
    style: crate::glyphs::Style,
    commands: &mut Vec<Command>,
    chosen: &mut crate::ui::controller_studio::Chosen,
    saved_shortcuts: &[nightjar_policy::shortcuts::Shortcut],
    test: &mut crate::ui::controller_studio::ControllerTest,
    open_controllers: &mut Option<bool>,
    open_page: &mut Option<Screen>,
) {
    rows.section(ui, en("Controller"));
    let mut section =
        |ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>, links: &mut _, commands: &mut _| {
            controller_rows(
                ui,
                hosts,
                screen,
                pads,
                s,
                rows,
                layered,
                layers,
                links,
                style,
                commands,
                open_controllers,
                open_page,
            );
        };
    remote_use_row(ui, s, rows);
    if open == en("Controller") && !rows.listing() {
        if rows.apple_tv {
            // The controller's picture is a card of its own under it.
            rows.section(ui, en("Controller"));
            ui.add_space(space::XL);
        }
        controller_card::draw(
            ui,
            s,
            rows,
            pads,
            pad_rumble_support,
            layers,
            style,
            chosen,
            test,
            links,
            commands,
        );
        let keys = chosen.part.rows();
        rows.part = Some((keys, true));
        section(ui, s, rows, links, commands);
        if !layered {
            controller_card::wheel(ui, s, saved_shortcuts, chosen, rows, links);
        }
        // The others are a card of their own.
        rows.section(ui, en("Controller"));
        ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
        rows.part = Some((keys, false));
    }
    section(ui, s, rows, links, commands);
    rows.part = None;
}

fn remote_use_row(ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>) {
    // The Siri Remote is no controller to the PC, so the row needs none, connected or enabled.
    // Only an Apple TV draws it (`tv::is_apple_tv_only`).
    setting_row(
        ui,
        s,
        rows,
        &["siri_remote_use"],
        en("Remote use"),
        en(
            "What the Siri Remote does in a stream. Default controls only Nightjar and sends nothing to the PC. Mouse moves the PC’s pointer with the clickpad. TV remote mode sends directions, Select, Back and Play to the app on the PC.",
        ),
        |ui, s| {
            widgets::choice(
                ui,
                "siri-remote-use",
                &mut s.siri_remote_use,
                nightjar_policy::siri_remote::Use::ALL,
                |kind| tr(crate::config::siri_remote_use_label(kind)).to_owned(),
            )
        },
    );
}

/// The controllers connected now, where a press changes who is Player 1. None with fewer than two.
fn player_rows(
    ui: &mut Ui,
    players: &[crate::pads_view::PlayerRow],
    s: &mut Settings,
    rows: &mut Rows<'_>,
    commands: &mut Vec<Command>,
) {
    use crate::ui::players;
    let mut watch = players::Watch::default();
    // As wide as the widest, so the buttons line up.
    let size = Size::CONTROL;
    let width = (players.iter())
        .filter_map(|player| player.action())
        .map(|action| Face::new(None, &action, Tone::Quiet, size).width(ui))
        .fold(0.0, f32::max);
    for (at, player) in players.iter().enumerate() {
        rows.action("controller_players");
        let wide = ui.available_width() > row::WIDE_FROM + 2.0 * space::L;
        if at == 0 {
            let help = en("Stays until Nightjar closes. The new Player 1 rumbles briefly.");
            rows.note(tr(help).to_owned(), *ON_SURFACE_VARIANT);
        }
        let title = player.title();
        let button = setting_row(ui, s, rows, &[], &title, "", |ui, _| {
            let Some(action) = player.action() else {
                // Player 1 is only named, in a line as high as the others where the buttons stand beside them.
                let high = if wide { size.height } else { 0.0 };
                return ui.allocate_response(vec2(0.0, high), egui::Sense::hover());
            };
            let button = button_at_least(
                ui,
                Some(players::line_id(at)),
                None,
                &action,
                None,
                Tone::Quiet,
                size,
                width,
            );
            ui.ctx().accesskit_node_builder(button.id, |node| {
                node.set_label(title.as_str());
                node.set_description(action.as_str());
            });
            button
        });
        if let Some(button) = button {
            watch.line(at, player, &button);
        }
    }
    commands.extend(watch.end(ui.ctx()).into_iter().map(Command::Player));
}

#[allow(clippy::too_many_arguments)]
fn controller_rows(
    ui: &mut Ui,
    hosts: &Hosts,
    screen: Screen,
    pads: &crate::pads_view::PadsView,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    layered: bool,
    layers: &crate::controller_layers::MappingLayers,
    links: &mut Vec<(&'static str, Response)>,
    style: crate::glyphs::Style,
    commands: &mut Vec<Command>,
    open_controllers: &mut Option<bool>,
    open_page: &mut Option<Screen>,
) {
    let tv = rows.tv;
    setting_row(
        ui,
        s,
        rows,
        &["controllers", "multi_controller"],
        "Controllers",
        "Separate players assigns each controller its own slot. Single player combines all controllers into Player 1; Off disables controller input.",
        |ui, s| {
            let current = Controllers::from_saved(s.controllers, s.multi_controller);
            let mut choice = current;
            let response = widgets::choice(ui, "controllers", &mut choice, Controllers::ALL, |v| {
                tr(controllers_name(v))
            });
            if choice != current {
                (s.controllers, s.multi_controller) = choice.to_saved(s.multi_controller);
            }
            response
        },
    );
    // Who is who now is no setting of a PC, game or profile.
    if !layered {
        if let Some(live) = &pads.stream_players {
            player_rows(ui, live, s, rows, commands);
        } else if Controllers::from_saved(s.controllers, s.multi_controller)
            == Controllers::PlayerEach
        {
            player_rows(ui, &pads.player_rows(), s, rows, commands);
        }
    }
    // A profile has no remaps of its own.
    if !matches!(screen, Screen::ProfileSettings(_)) {
        use crate::controller_layers::remaps;
        let game = matches!(screen, Screen::AppSettings(_));
        rows.action("controller_buttons");
        // Only the scope being edited counts toward Customized.
        rows.held = match screen {
            Screen::AppSettings(_) => remaps(&layers.game),
            Screen::HostSettings(_) => remaps(&layers.pc),
            _ => pads.mappings.values().any(|map| {
                *map != crate::gamepad_types::Mapping {
                    name: map.name.clone(),
                    ..Default::default()
                }
            }),
        };
        if layered {
            let source = if remaps(&layers.game) {
                tr("For this game")
            } else if remaps(&layers.pc) && game {
                tr("Set for this PC")
            } else if remaps(&layers.pc) {
                tr("For this PC")
            } else {
                tr("From main settings")
            };
            rows.note(source.to_owned(), *ON_SURFACE_VARIANT);
        }
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Button remapping",
            if layered {
                en(
                    "Remap the buttons, back paddles, sticks and triggers of a controller here only. The rest follows the main settings. Changes apply when the next stream starts.",
                )
            } else {
                en(
                    "Remap buttons and sticks or change the controller type reported to the PC when games show the wrong button icons.",
                )
            },
            |ui, _| {
                let button = quiet_button(ui, "Button remapping");
                if button.clicked() {
                    *open_controllers = Some(false);
                }
                links.push(("controllers-link", button.clone()));
                button
            },
        );
    }
    if !layered {
        rows.action("controller_test");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Controller test",
            "Test live button presses, stick movement, triggers, rumble, and motion sensors.",
            |ui, _| {
                let button = quiet_button(ui, "Test");
                if button.clicked() {
                    *open_controllers = Some(true);
                }
                links.push(("controller-test-link", button.clone()));
                button
            },
        );
    }
    // Main rows while controllers reach the PC, then the rest of the group behind the fold.
    rows.when(s.controllers);
    // Off stops every vibration a game asks for; the others shape it.
    setting_row(
        ui,
        s,
        rows,
        &["rumble_feel"],
        "Vibration",
        "Adjusts rumble intensity. Standard uses the game's original vibration; Strong boosts weak rumble for small motors, Subtle softens harsh rumble.",
        |ui, s| {
            widgets::choice(
                ui,
                "vibration",
                &mut s.rumble_feel,
                nightjar_policy::rumble::RumbleFeel::ALL,
                |feel| tr(crate::config::rumble_feel_label(feel)).to_owned(),
            )
        },
    );
    // The way back to the access help, also after "Don't show this again", and with controllers off
    // or none connected. A folded row, so it is drawn after the section's last main row.
    rows.always();
    #[cfg(target_os = "macos")]
    if !layered {
        rows.action("steam_controller_access");
        if s.input_monitoring_help_hidden {
            let off = en("Automatic reminders are off. Showing the help turns them back on.");
            rows.note(tr(off).to_owned(), *ON_SURFACE_VARIANT);
        }
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Steam Controller access",
            en(
                "Nightjar needs macOS Input Monitoring to read a Steam Controller. See whether it is on, and how to turn it on.",
            ),
            |ui, s| {
                let label = if s.input_monitoring_help_hidden {
                    en("Show help and reminders")
                } else {
                    en("Show help")
                };
                let button = quiet_button(ui, label);
                if button.clicked() {
                    if std::mem::take(&mut s.input_monitoring_help_hidden) {
                        commands.push(Command::SaveSettings);
                    }
                    commands.push(Command::ShowInputMonitoringHelp);
                }
                button
            },
        );
    }
    // Every controller shortcut in one place (nightjar#452), in the order Android's group has them.
    rows.group(en("Controller shortcuts"));
    rows.when(s.controllers);
    // Always in view: a hint shows only on hover or focus, and this row has nothing to focus.
    let how = en(
        "By default: press Start+Select together, or hold Guide (Home/PS) for a second. The rows below change this. On a PlayStation controller Start is Options and Select is Create (Share on PS4).",
    );
    rows.note(tr(how).to_owned(), *ON_SURFACE_VARIANT);
    rows.action("controller_shortcuts_help");
    setting_row(
        ui,
        s,
        rows,
        &[],
        "Control Center from a controller",
        how,
        |ui, _| ui.allocate_response(Vec2::ZERO, Sense::hover()),
    );
    setting_row(
        ui,
        s,
        rows,
        &["gamepad_menu_combo"],
        "Buttons to show/hide the Control Center",
        "Hold this button combo to open the Control Center, and again to close it. Pick a combo your games do not use; the stream exit shortcut can’t be picked.",
        |ui, s| {
            // The quit combo is not offered here: one combination does one thing.
            let quit = s.gamepad_quit_combo;
            Combo::from_id_salt("gamepad-menu-combo")
                .selected_text(menu_combo_name(s.gamepad_menu_combo, style))
                .show_ui(ui, |ui| {
                    for combo in crate::config::GamepadMenuCombo::ALL
                        .into_iter()
                        .filter(|combo| combo.quit() != Some(quit))
                    {
                        ui.selectable_value(
                            &mut s.gamepad_menu_combo,
                            combo,
                            menu_combo_name(combo, style),
                        );
                    }
                })
                .response
        },
    );
    resolve_combo_conflict(s, rows);
    setting_row(
        ui,
        s,
        rows,
        &["guide_hold_ms"],
        "Guide hold for Control Center",
        "How long to hold the Guide button to open the Control Center (short presses go to the PC). Set to Off if games use long Guide presses.",
        |ui, s| {
            widgets::choice(
                ui,
                "guide-hold",
                &mut s.guide_hold_ms,
                crate::config::GUIDE_HOLD_MS,
                guide_hold_name,
            )
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["back_opens_menu", "back_as_guide"],
        "Back button",
        "Choose what the Back/Select button does: send Back to the PC, open Control Center, or send Guide (Home/PS).",
        |ui, s| {
            let current = BackButton::from_saved(s.back_opens_menu, s.back_as_guide);
            let mut choice = current;
            let response = widgets::choice(ui, "back-button", &mut choice, BackButton::ALL, |v| {
                tr(back_button_name(v))
            });
            if choice != current {
                (s.back_opens_menu, s.back_as_guide) = choice.to_saved();
            }
            response
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["gamepad_quit_combo"],
        "Stream exit shortcut",
        "Hold this button combo to exit the stream without opening the Control Center. Pick a combo your games do not use.",
        |ui, s| {
            // The Control Center's combo is not offered here: one combination does one thing.
            let menu = s.gamepad_menu_combo;
            Combo::from_id_salt("gamepad-quit-combo")
                .selected_text(style.quit_combo(s.gamepad_quit_combo))
                .show_ui(ui, |ui| {
                    for combo in std::iter::once(crate::config::GamepadQuitCombo::Off)
                        .chain(crate::config::GamepadQuitCombo::ALL)
                        .filter(|&combo| Some(combo) != menu.quit())
                    {
                        ui.selectable_value(
                            &mut s.gamepad_quit_combo,
                            combo,
                            style.quit_combo(combo),
                        );
                    }
                })
                .response
        },
    );
    // A file can give the exit shortcut the Control Center's combo; that one goes back to its
    // default, Start+Select, which no exit shortcut is.
    resolve_combo_conflict(s, rows);
    setting_row(
        ui,
        s,
        rows,
        &["controller_mouse"],
        "Controller mouse mode",
        "Hold Start to toggle between gamepad and mouse mode. Turn off if triggered accidentally; the Control Center Mouse tile still works.",
        |ui, s| toggle(ui, &mut s.controller_mouse),
    );
    rows.always();
    let controllers = || trf("Not used without {}", &[&tr("Controllers")]);
    rows.requires(s.controllers, "controllers", en("Controllers"), controllers);
    rows.requires(
        s.controller_mouse,
        "controller_mouse",
        en("Controller mouse mode"),
        || tr("Turn on Controller mouse.").to_owned(),
    );
    setting_row(
        ui,
        s,
        rows,
        &["analog_scrolling"],
        "Mouse-mode scroll stick",
        "Choose which stick scrolls in controller mouse mode while the other moves the cursor.",
        |ui, s| {
            use crate::config::AnalogScrolling;
            widgets::choice(
                ui,
                "analog-scrolling",
                &mut s.analog_scrolling,
                [
                    AnalogScrolling::Off,
                    AnalogScrolling::Left,
                    AnalogScrolling::Right,
                ],
                scrolling_name,
            )
        },
    );
    setting_row(
        ui,
        s,
        rows,
        &["mouse_fixed_step"],
        "Step-based controller mouse",
        "In controller mouse mode, hold X to nudge the cursor in fixed pixel steps for tiny UI targets. Press Y to cycle step size (1-128 px).",
        |ui, s| toggle(ui, &mut s.mouse_fixed_step),
    );
    setting_row(
        ui,
        s,
        rows,
        &["mouse_emulation_sensitivity"],
        "Controller mouse sensitivity",
        "Cursor speed in controller mouse mode. Lower values make fine aiming easier.",
        |ui, s| {
            slider(
                ui,
                &mut s.mouse_emulation_sensitivity,
                (nightjar_policy::controller::state_machine::MIN_MOUSE_SENSITIVITY_PERCENT as u32)
                    ..=(nightjar_policy::controller::state_machine::MAX_MOUSE_SENSITIVITY_PERCENT
                        as u32),
                5.0,
                percent,
                |rail| rail,
                |field| field.suffix("%"),
            )
        },
    );
    rows.always();
    rows.when(s.controllers);
    setting_row(
        ui,
        s,
        rows,
        &["gamepad_radial_wheel"],
        "Hold Start radial wheel",
        "Hold Start for shortcuts to the stream menu, mouse mode, keyboard, stats, screenshot, clip, microphone and Leave. Tap Start to send it to the game. With the wheel off, holding Start still controls mouse mode.",
        |ui, s| toggle(ui, &mut s.gamepad_radial_wheel),
    );
    rows.always();
    rows.requires(s.controllers, "controllers", en("Controllers"), controllers);
    rows.requires(
        s.gamepad_radial_wheel,
        "gamepad_radial_wheel",
        en("Hold Start radial wheel"),
        || tr("Turn on the radial wheel.").to_owned(),
    );
    setting_row(
        ui,
        s,
        rows,
        &["gamepad_radial_wheel_button"],
        "Radial wheel button",
        "Which button opens the radial wheel when held. Start is the default; Guide frees Start long-press for games and replaces holding Guide for the Control Center.",
        |ui, s| {
            widgets::choice(
                ui,
                "gamepad-radial-wheel-button",
                &mut s.gamepad_radial_wheel_button,
                nightjar_policy::radial_wheel::HoldButton::ALL,
                |each| tr(crate::config::radial_wheel_button_label(each)).to_owned(),
            )
        },
    );
    if !layered {
        setting_row(
            ui,
            s,
            rows,
            &["radial_wheel_slots"],
            "Places on the wheel",
            "Choose what sits in each of the eight places: a wheel action, a built-in shortcut such as Alt+Tab, a Control Center tile, a saved shortcut, or nothing.",
            |ui, _| {
                let places = quiet_button(ui, "Change");
                if places.clicked() {
                    *open_page = Some(Screen::WheelPlaces);
                }
                links.push(("wheel-places-link", places.clone()));
                places
            },
        );
    }
    rows.always();
    rows.when(s.controllers);
    if !layered {
        rows.action("controller_combos");
        setting_row(
            ui,
            s,
            rows,
            &[],
            "Keyboard shortcuts on controller combos",
            "Open a saved keyboard shortcut and set its Controller combo: Select with X, B, A or a D-pad direction then sends it to the PC, without opening the Control Center.",
            |ui, _| {
                let shortcuts = quiet_button(ui, "Change");
                if shortcuts.clicked() {
                    commands.push(Command::Shortcuts);
                }
                links.push(("controller-combos-link", shortcuts.clone()));
                shortcuts
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["controller_button_combos"],
            "Button combinations",
            "Press 2 to 4 controller buttons together to hold Guide, Quick Access or another button on the PC.",
            |ui, _| {
                let combos = quiet_button(ui, "Change");
                if combos.clicked() {
                    *open_page = Some(Screen::ButtonCombos);
                }
                links.push(("button-combos-link", combos.clone()));
                combos
            },
        );
    }
    for (hotkey, label) in [
        (Hotkey::Y, en("Y in the Control Center")),
        (Hotkey::X, en("X in the Control Center")),
        (Hotkey::Lb, en("LB in the Control Center")),
        (Hotkey::Rb, en("RB in the Control Center")),
    ] {
        // Where a profile sets the buttons, Reset goes back to the main settings' one.
        let main = rows
            .profile
            .as_ref()
            .filter(|profile| profile.own.has(&["stream_menu_buttons"]))
            .map(|profile| profile.main.stream_menu_buttons.clone());
        let defaults = &rows.defaults.stream_menu_buttons;
        let under = main.as_ref().unwrap_or(defaults).get(&hotkey).cloned();
        let chosen = s.stream_menu_buttons.get(&hotkey);
        let differs = chosen != under.as_ref();
        rows.held = chosen != defaults.get(&hotkey);
        rows.under = main.as_ref().map(|main| super::rows::Under {
            value: super::rows::stream_menu_button_name(under.as_deref()),
            // All four hold the main settings' button: any Reset takes the setting out of the profile.
            release: *main == s.stream_menu_buttons,
        });
        rows.defer_reset();
        rows.custom_reset(en("Default"), differs);
        // All four buttons share a setting, but each has its own focus and Reset.
        rows.action(hotkey.cap());
        setting_row(
            ui,
            s,
            rows,
            &["stream_menu_buttons"],
            label,
            "Shortcut action for this button while the Control Center is open. Actions that leave the stream ask for confirmation first.",
            |ui, s| stream_menu_button(ui, s, hotkey),
        );
        if rows.take_reset() {
            match under {
                Some(v) => {
                    s.stream_menu_buttons.insert(hotkey, v);
                }
                None => {
                    s.stream_menu_buttons.remove(&hotkey);
                }
            }
            // Nothing of its own is left in the profile.
            if main.is_some_and(|main| main == s.stream_menu_buttons)
                && let Some(profile) = rows.profile.as_mut()
            {
                profile.own.clear(&["stream_menu_buttons"]);
            }
        }
    }
    rows.always();
    if rows.ios {
        rows.group(en("On-screen controls"));
        setting_row(
            ui,
            s,
            rows,
            &["show_onscreen_controls"],
            "On-screen controls",
            "Show a virtual touch gamepad overlay during streams.",
            |ui, s| toggle(ui, &mut s.show_onscreen_controls),
        );
        rows.when(s.show_onscreen_controls);
        setting_row(
            ui,
            s,
            rows,
            &["osc_below"],
            "Controls below the picture",
            "The picture moves up and gets smaller if needed, so the controls sit below it and don’t cover the game.",
            |ui, s| toggle(ui, &mut s.osc_below),
        );
        setting_row(
            ui,
            s,
            rows,
            &["osc_auto_hide"],
            "Auto-hide with physical controller",
            "Hide the virtual gamepad automatically while a Bluetooth or USB controller is connected.",
            |ui, s| toggle(ui, &mut s.osc_auto_hide),
        );
        setting_row(
            ui,
            s,
            rows,
            &["osc_only_l3_r3"],
            "Only show L3 and R3",
            "Show only stick-click buttons on screen for grips or controllers missing L3 and R3.",
            |ui, s| toggle(ui, &mut s.osc_only_l3_r3),
        );
        setting_row(
            ui,
            s,
            rows,
            &["osc_opacity"],
            "On-screen controls opacity",
            "Opacity of the virtual touch gamepad overlay.",
            |ui, s| {
                slider(
                    ui,
                    &mut s.osc_opacity,
                    10..=100,
                    5.0,
                    percent,
                    |rail| rail.step_by(5.0),
                    |field| field.suffix("%"),
                )
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["osc_scale"],
            "On-screen controls size",
            "Overall scale of virtual gamepad buttons and thumbsticks.",
            |ui, s| {
                slider(
                    ui,
                    &mut s.osc_scale,
                    nightjar_policy::onscreen_pad::PAD_SIZES,
                    5.0,
                    percent,
                    |rail| rail.step_by(5.0),
                    |field| field.suffix("%"),
                )
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["osc_stick_mode"],
            "Virtual stick mode",
            "Floating centers the stick where your thumb lands; Fixed keeps the stick anchored in place.",
            |ui, s| {
                use nightjar_policy::onscreen_pad::OscStickMode as M;
                widgets::choice(
                    ui,
                    "osc-stick-mode",
                    &mut s.osc_stick_mode,
                    [M::Floating, M::Fixed],
                    |v| tr(super::ios::osc_stick_mode_name(v)),
                )
            },
        );
        setting_row(
            ui,
            s,
            rows,
            &["osc_haptics"],
            "On-screen button haptics",
            "Play subtle haptic feedback when pressing virtual gamepad buttons.",
            |ui, s| toggle(ui, &mut s.osc_haptics),
        );
        rows.always();
        setting_row(
            ui,
            s,
            rows,
            &["device_haptics_fallback"],
            "Device haptics fallback",
            "Play game rumble on this device’s Taptic Engine when no rumble-capable controller is connected.",
            |ui, s| toggle(ui, &mut s.device_haptics_fallback),
        );
        setting_row(
            ui,
            s,
            rows,
            &["gamepad_motion_fallback"],
            "Use device motion sensor",
            "Send this device’s gyroscope and accelerometer when a connected controller has no motion sensor.",
            |ui, s| toggle(ui, &mut s.gamepad_motion_fallback),
        );
    }
    rows.group(en("Controllers"));
    rows.when(s.controllers);
    let extended_controllers = offers_extended_emulated_controllers(screen, hosts);
    setting_row(
        ui,
        s,
        rows,
        &["emulated_controller"],
        "Emulated controller",
        "Controller model emulated on the PC. Automatic uses the PC’s setting or each controller’s Connect as choice.",
        |ui, s| {
            Combo::from_id_salt("emulated-controller")
                .selected_text(emulated_controller_name(&s.emulated_controller))
                .height(480.0)
                .show_ui(ui, |ui| {
                    for (value, label) in EMULATED_CONTROLLER_BASE {
                        let selected = emulated_controller_matches(&s.emulated_controller, value);
                        if ui.selectable_label(selected, tr(label)).clicked() {
                            s.emulated_controller = value.to_owned();
                        }
                    }
                    for (value, label) in EMULATED_CONTROLLER_EXTENDED {
                        let selected = emulated_controller_matches(&s.emulated_controller, value);
                        if !extended_controllers && !selected {
                            continue;
                        }
                        if ui.selectable_label(selected, tr(label)).clicked() {
                            s.emulated_controller = value.to_owned();
                        }
                    }
                })
                .response
        },
    );
    // For every controller whose buttons page sets none of its own.
    setting_row(
        ui,
        s,
        rows,
        &["deadzone"],
        "Stick dead zone",
        "Ignores small stick movement near the center. Raise to fix stick drift; games may still apply their own dead zone.",
        |ui, s| {
            slider(
                ui,
                &mut s.deadzone,
                crate::config::DEADZONE,
                1.0,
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
        &["stick_outer_deadzone"],
        "Stick outer dead zone",
        "Reaches 100% stick input before hitting the outer rim. Raise only if a worn stick cannot reach full speed at the edge.",
        |ui, s| {
            slider(
                ui,
                &mut s.stick_outer_deadzone,
                0..=u32::from(crate::gamepad_types::MAX_STICK_OUTER_DEADZONE),
                1.0,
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
        &["trigger_deadzone"],
        "Trigger dead zone",
        "Ignores accidental light trigger touches. Raise if triggers activate on their own.",
        |ui, s| {
            slider(
                ui,
                &mut s.trigger_deadzone,
                0..=u32::from(crate::gamepad_types::MAX_TRIGGER_DEADZONE),
                1.0,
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
        &["controller_motion"],
        "Motion controls",
        "Sends controller gyro and accelerometer data for motion aiming. Turn off if games switch to wrong PlayStation button prompts.",
        |ui, s| toggle(ui, &mut s.controller_motion),
    );
    rows.when(s.controller_motion);
    setting_row(
        ui,
        s,
        rows,
        &["gyro_button"],
        "Gyro button",
        "Aim with the gyro only while you hold this button, or switch the gyro with it. The button still does its job in the game. If a game ignores the gyro, turn on Steam Input for it on the PC.",
        |ui, s| {
            Combo::from_id_salt("gyro-button")
                .selected_text(gyro_button_name(s.gyro_button))
                .height(480.0)
                .show_ui(ui, |ui| {
                    for each in nightjar_policy::controller::gyro_button::GyroButton::ALL {
                        ui.selectable_value(&mut s.gyro_button, each, gyro_button_name(each));
                    }
                })
                .response
        },
    );
    rows.always();
    rows.when(s.controllers);
    setting_row(
        ui,
        s,
        rows,
        &["swap_face_buttons"],
        "Nintendo button layout",
        "Swaps A/B and X/Y so Nintendo controllers match the letters printed on their buttons.",
        |ui, s| toggle(ui, &mut s.swap_face_buttons),
    );
    setting_row(
        ui,
        s,
        rows,
        &["gamepad_touchpad_as_mouse"],
        "Controller touchpad as mouse",
        "Use a DualSense or DualShock touchpad as a mouse. Turn off for games that use native touchpad input.",
        |ui, s| toggle(ui, &mut s.gamepad_touchpad_as_mouse),
    );
    setting_row(
        ui,
        s,
        rows,
        &["background_controllers"],
        "Background controller input",
        "Keep sending controller input to the stream even when Nightjar is not the focused window.",
        |ui, s| toggle(ui, &mut s.background_controllers),
    );
    if cfg!(target_os = "linux") {
        setting_row(
            ui,
            s,
            rows,
            &["local_steam_buttons"],
            "Keep Steam buttons on this device",
            "The Steam and Quick Access (…) buttons open Steam's menus here instead of reaching the PC. They no longer open the Control Center.",
            |ui, s| toggle(ui, &mut s.local_steam_buttons),
        );
    }
    // Steam gives its virtual controller, which its layouts drive, only to what it started.
    if (crate::platform_hooks::hooks().launched_in_steam)() {
        setting_row(
            ui,
            s,
            rows,
            &["steam_game_layout"],
            "Use the game's Steam controller layout",
            "From the next stream, use the layout you chose for the game in Steam on this device, not the one on the PC. Turn on Steam Input for Nightjar and choose a gamepad layout for the game.",
            |ui, s| toggle(ui, &mut s.steam_game_layout),
        );
    }
    if cfg!(any(target_os = "linux", windows, target_os = "macos")) && !layered {
        setting_row(
            ui,
            s,
            rows,
            &["steam_controller_direct"],
            "Read Steam Controller (2026) directly",
            "Gives the PC its trackpads, grips and gyro. Automatic leaves it to Steam Input when Nightjar runs under Steam. With Steam Input active, presses can arrive twice.",
            |ui, s| {
                widgets::choice(
                    ui,
                    "steam_controller_direct",
                    &mut s.steam_controller_direct,
                    crate::config::SteamControllerDirect::ALL,
                    |v| tr(v.label()),
                )
            },
        );
    }
    rows.always();
    if !layered {
        setting_row(
            ui,
            s,
            rows,
            &["disable_ui_gamepad"],
            "Disable controller UI navigation",
            "Stops controllers from navigating Nightjar's launcher menus while preserving full in-stream controller input. Useful on desktops where controllers wake menus unintentionally.",
            |ui, s| toggle(ui, &mut s.disable_ui_gamepad),
        );
    }
    // How the stream menu opens and what it holds, as Android's Stream menu group. The
    // on-screen menu button is under Streaming here.
    rows.group(en("Control Center"));
    let editor = ui.make_persistent_id("settings-control-center-editor");
    let mut expanded = ui.data(|d| d.get_temp::<bool>(editor).unwrap_or_default());
    if setting_row(ui, s, rows, &["control_center_favorites"], "Edit Control Center",
        "Choose up to seven actions and a compact layout. Unavailable actions stay saved for your next stream.",
        |ui,_| {
            let response = quiet_button(ui, "Change");
            if response.clicked() {
                expanded = !expanded;
                ui.data_mut(|d| d.insert_temp(editor, expanded));
            }
            response
        }).is_some() && expanded {
        crate::stream_menu::favorites::edit(ui, &mut s.control_center_favorites, tv);
    }
    setting_row(
        ui,
        s,
        rows,
        &["control_center_scale"],
        "Control Center size",
        "Adjusts the size of the in-stream Control Center without scaling the game video. Auto follows Interface scale and is smaller on computers.",
        |ui, s| {
            let name = |scale: u32| {
                if scale == 0 {
                    tr("Auto (follows Interface scale)").to_owned()
                } else {
                    format!("{}%", crate::config::nearest_control_center_scale(scale))
                }
            };
            Combo::from_id_salt("control-center-scale")
                .selected_text(name(s.control_center_scale))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.control_center_scale, 0, name(0));
                    let on = crate::ui::viewport_scale::overlay_size_here(ui.ctx(), tv);
                    let current =
                        crate::config::nearest_control_center_scale(s.control_center_scale);
                    for step in CONTROL_CENTER_SCALE_STEPS {
                        if step == current || nightjar_policy::overlay::Center::offers(&on, step) {
                            ui.selectable_value(&mut s.control_center_scale, step, name(step));
                        }
                    }
                })
                .response
        },
    );
    rows.always();
    rows.group(en("USB"));
    rows.when(s.controllers);
    setting_row(
        ui,
        s,
        rows,
        &["controller_audio"],
        "USB DualSense audio and haptics",
        "Enables waveform haptics, speaker, headset, and microphone on a wired DualSense controller. Requires PC support.",
        |ui, s| toggle(ui, &mut s.controller_audio),
    );
    rows.always();
    if rows.layer.is_none() {
        setting_row(
            ui,
            s,
            rows,
            &["usb_ask"],
            "Ask about USB devices",
            "Asks once whether to use a wheel, pedals, a flight stick or a drawing tablet on the PC when you plug it in. Turn it off to choose only in the list of USB devices.",
            |ui, s| toggle(ui, &mut s.usb_ask),
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["usb_auto_forwarding"],
        "Automatic USB forwarding",
        "Devices that come along by themselves go to the PC when the stream starts or you plug them in. Turn this off to keep them here and choose in the list of USB devices.",
        |ui, s| toggle(ui, &mut s.usb_auto_forwarding),
    );
}

fn resolve_combo_conflict(s: &mut Settings, rows: &mut Rows<'_>) {
    if s.gamepad_menu_combo.quit() != Some(s.gamepad_quit_combo) {
        return;
    }
    s.gamepad_menu_combo = crate::config::GamepadMenuCombo::default();
    if let Some((inherited, overrides)) = &mut rows.layer {
        if s.gamepad_menu_combo == inherited.gamepad_menu_combo {
            overrides.clear(&["gamepad_menu_combo"]);
        } else {
            overrides.capture(s, &["gamepad_menu_combo"]);
        }
    }
}
