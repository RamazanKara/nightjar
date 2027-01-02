//! A PC's own pages (details, address, co-op sessions, shared folders) and the controller page.

use super::host_details_limiter::value_row;
use super::settings::{RowAct, more_button};
use super::*;
use nightjar_policy::{away::Advice, internet_path::InternetPath};

impl Launcher {
    pub(super) fn controllers_page(
        &mut self,
        ui: &mut Ui,
        pads: &crate::pads_view::PadsView,
        commands: &mut Vec<Command>,
    ) {
        use super::controller_remaps::Remaps;
        use crate::gamepad_types::{
            BUTTON_MAP, BUTTON_NAMES, CONNECT_AS, GYRO_AXIS_NAMES, MAX_GYRO_SPEED,
            MAX_TRIGGER_DEADZONE, MIN_GYRO_SPEED, Mapping,
        };
        // Any attached controller can end it, also when the one chosen here is not connected.
        let testing = self.controller_test.running();
        if testing {
            let swap = self.settings.swap_face_buttons;
            controller_studio::page_line(ui, &mut self.controller_test, pads, swap);
        }
        self.close_row_menu_on_arrival();
        let find = self.pressed_to_find(ui, pads, commands);
        // "For this PC" or "For this game", None in the main settings.
        let own = match self.controller_scope {
            ControllerScope::Main => None,
            ControllerScope::Pc(_) => Some(en("For this PC")),
            ControllerScope::Game(_) => Some(en("Custom for this game")),
        };
        let selected = if self.controller_key.is_empty() {
            tr("Choose a controller")
        } else {
            nightjar_policy::controller::player_order::short_name(&self.controller_mapping.name)
        };
        let players = nightjar_policy::controllers::Controllers::from_saved(
            self.settings.controllers,
            self.settings.multi_controller,
        );
        // The controller, and what can be done with all of its mapping at the end of its name.
        let (chooser, more) = ui
            .horizontal(|ui| {
                let end = CONTROL_HEIGHT + ui.spacing().item_spacing.x;
                let room = vec2(ui.available_width() - end, CONTROL_HEIGHT);
                let across = Layout::left_to_right(Align::Center);
                let chooser = ui.allocate_ui_with_layout(room, across, |ui| {
                    ui.set_max_width(room.x);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    Combo::from_id_salt("controller-model")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for pad in &pads.pads {
                                let player = players.sent_index(pad.index);
                                let line = crate::pads_view::player_line(player, &pad.name);
                                if ui
                                    .selectable_label(pad.key == self.controller_key, line)
                                    .clicked()
                                {
                                    commands.push(Command::EditController {
                                        key: pad.key.clone(),
                                        name: pad.name.clone(),
                                    });
                                }
                            }
                            for (key, mapping) in &pads.mappings {
                                if !pads.pads.iter().any(|p| &p.key == key)
                                    && ui
                                        .selectable_label(
                                            *key == self.controller_key,
                                            trf("{} (disconnected)", &[&mapping.name]),
                                        )
                                        .clicked()
                                {
                                    commands.push(Command::EditController {
                                        key: key.clone(),
                                        name: mapping.name.clone(),
                                    });
                                }
                            }
                            // Disconnected models known only through this scope or its PC.
                            let inherited = self.inherited_maps.iter().filter(|(key, _)| {
                                matches!(self.controller_scope, ControllerScope::Game(_))
                                    && !self.edit_maps.contains_key(*key)
                            });
                            for (key, layer) in
                                self.edit_maps.iter().chain(inherited).filter(|(key, _)| {
                                    own.is_some()
                                        && !pads.mappings.contains_key(*key)
                                        && !pads.pads.iter().any(|p| &p.key == *key)
                                })
                            {
                                let name = layer.name().unwrap_or(key);
                                let line = trf("{} (disconnected)", &[&name]);
                                if ui
                                    .selectable_label(*key == self.controller_key, line)
                                    .clicked()
                                {
                                    commands.push(Command::EditController {
                                        key: key.clone(),
                                        name: name.to_owned(),
                                    });
                                }
                            }
                        })
                });
                let name = &self.controller_mapping.name;
                let more = (!self.controller_key.is_empty())
                    .then(|| more_button(ui, Id::unique("controller-more"), name));
                (chooser.inner, more)
            })
            .inner;
        if std::mem::take(&mut self.focus_screen) {
            chooser.response.request_focus();
        }
        if self.controller_key.is_empty() {
            if testing
                && let Some(pad_key) = controller_studio::test_pad(
                    ui,
                    &self.settings,
                    None,
                    &Mapping::default(),
                    &self.pad_rumble_support,
                )
            {
                commands.push(Command::TestControllerRumble { pad_key });
            }
            ui.label(tr("Connect a controller to create a mapping."));
            return;
        }
        let acts = [RowAct::new((), Icon::Refresh, en("Reset mapping"))];
        if let Some(more) = more
            && self.row_menu(ui, &more, &acts).is_some()
        {
            self.controller_editor.cancel();
            if own.is_some() {
                self.edit_maps.remove(&self.controller_key);
            } else {
                self.controller_mapping = Mapping {
                    name: self.controller_mapping.name.clone(),
                    ..Default::default()
                };
            }
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        // Rows whose label says it all: the list beside each names what it is set to.
        const NO_HINT: &str = "";
        let pad = pads.pads.iter().find(|p| p.key == self.controller_key);
        let mut found = None;
        // In a PC's or game's remaps, what the controller plays with there; the lists change `layer`.
        let mut layer = self
            .edit_maps
            .get(&self.controller_key)
            .cloned()
            .unwrap_or_default();
        let before = layer.clone();
        let mut merged = own.map(|_| {
            self.edit_layers()
                .resolve(&self.controller_key, Some(&self.controller_mapping))
        });
        let settings = match own {
            Some(_) => &self.edit_settings,
            None => &self.settings,
        };
        let mapping = merged.as_mut().unwrap_or(&mut self.controller_mapping);
        column(ui, SETTINGS_W, |ui| {
            // While it is on, the controller's input shows here instead of moving the focus.
            row(
                ui,
                "Controller test",
                "Test live button presses, stick movement, triggers, rumble, and motion sensors.",
                |ui| {
                    let mut on = testing;
                    let response = toggle(ui, &mut on);
                    if on && !testing {
                        self.controller_editor.cancel();
                        self.controller_test.start();
                    } else if testing && !on {
                        self.controller_test.finish();
                    }
                    response
                },
            );
            if testing {
                let connected: Vec<_> = pads
                    .pads
                    .iter()
                    .filter(|p| p.key == self.controller_key)
                    .collect();
                if connected.is_empty() {
                    let _ = controller_studio::test_pad(
                        ui,
                        settings,
                        None,
                        mapping,
                        &self.pad_rumble_support,
                    );
                    ui.label(tr("This controller is disconnected."));
                }
                for pad in connected {
                    let pad = &self.controller_test.as_read(pad);
                    if let Some(pad_key) = ui
                        .push_id(pad.index, |ui| {
                            controller_studio::test_pad(
                                ui,
                                settings,
                                Some(pad),
                                mapping,
                                &self.pad_rumble_support,
                            )
                        })
                        .inner
                    {
                        commands.push(Command::TestControllerRumble { pad_key });
                    }
                    let report = pad.preview(mapping, settings);
                    let held = BUTTON_MAP
                        .iter()
                        .zip(BUTTON_NAMES)
                        .filter_map(|(flag, name)| (report.buttons & flag != 0).then_some(tr(name)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(trf(
                        "Controller {}: {}",
                        &[
                            &(pad.index + 1),
                            &if held.is_empty() {
                                tr("No buttons held")
                            } else {
                                held.as_str()
                            },
                        ],
                    ));
                    ui.label(trf(
                        "Left: {}, {}    Right: {}, {}    Triggers: {}, {}",
                        &[
                            &report.ls.0,
                            &report.ls.1,
                            &report.rs.0,
                            &report.rs.1,
                            &report.lt,
                            &report.rt,
                        ],
                    ));
                    if let Some(route) = pads.feedback_routes.get(&pad.id) {
                        ui.label(route);
                    }
                }
                ui.separator();
            }
            if own.is_some() {
                return;
            }
            if !testing {
                found = self.controller_editor.show(
                    ui,
                    &mut Remaps::Main(mapping),
                    pad,
                    &self.controller_key,
                    find,
                );
                ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            }
            let selected = CONNECT_AS
                .iter()
                .find(|(kind, _)| *kind == mapping.connect_as)
                .map_or(CONNECT_AS[0].1, |(_, label)| label);
            row(
                ui,
                "Connect as",
                "The controller type games see. Automatic uses the type the controller reports; pick another if games show the wrong buttons. Xbox sends no motion or touchpad.",
                |ui| {
                    Combo::from_id_salt("connect-as")
                        .selected_text(tr(selected))
                        .show_ui(ui, |ui| {
                            for (kind, label) in CONNECT_AS {
                                ui.selectable_value(&mut mapping.connect_as, kind, tr(label));
                            }
                        })
                        .response
                },
            );
            row(
                ui,
                "Stick dead zone",
                "Ignore small movements near the center, then scale smoothly to full travel.",
                |ui| {
                    slider(
                        ui,
                        &mut mapping.deadzone,
                        0..=50,
                        1.0,
                        percent,
                        |rail| rail,
                        |field| field.suffix("%"),
                    )
                },
            );
            row(
                ui,
                "Stick outer dead zone",
                "Reaches 100% stick input before hitting the outer rim. Raise only if a worn stick cannot reach full speed at the edge.",
                |ui| {
                    slider(
                        ui,
                        &mut mapping.stick_outer_deadzone,
                        0..=crate::gamepad_types::MAX_STICK_OUTER_DEADZONE,
                        1.0,
                        percent,
                        |rail| rail,
                        |field| field.suffix("%"),
                    )
                },
            );
            row(
                ui,
                "Trigger dead zone",
                "Ignore light trigger presses, then scale smoothly to full travel. Raise it if a resting trigger presses by itself.",
                |ui| {
                    slider(
                        ui,
                        &mut mapping.trigger_deadzone,
                        0..=MAX_TRIGGER_DEADZONE,
                        1.0,
                        percent,
                        |rail| rail,
                        |field| field.suffix("%"),
                    )
                },
            );
            section(ui, "Motion");
            const SOURCES: [&str; 3] = ["X", "Y", "Z"];
            let source_text = |source: i8| {
                let axis = SOURCES[usize::from(source.unsigned_abs().clamp(1, 3)) - 1];
                if source < 0 {
                    trf("{} (inverted)", &[&axis])
                } else {
                    axis.to_owned()
                }
            };
            for (i, name) in GYRO_AXIS_NAMES.iter().enumerate() {
                let mut chosen = mapping.gyro_axes[i];
                row(ui, name, NO_HINT, |ui| {
                    Combo::from_id_salt(("gyro-mapping", i))
                        .selected_text(source_text(chosen))
                        .show_ui(ui, |ui| {
                            for source in [1i8, -1, 2, -2, 3, -3] {
                                ui.selectable_value(&mut chosen, source, source_text(source));
                            }
                        })
                        .response
                });
                if chosen != mapping.gyro_axes[i] {
                    mapping.set_gyro_axis(i, chosen);
                }
            }
            let speed = en(
                "Speeds motion aiming up or slows it down; 100% sends the controller’s own speed.",
            );
            row(ui, "Left and right sensitivity", speed, |ui| {
                slider(
                    ui,
                    &mut mapping.gyro_yaw,
                    MIN_GYRO_SPEED..=MAX_GYRO_SPEED,
                    5.0,
                    percent,
                    |rail| rail,
                    |field| field.suffix("%"),
                )
            });
            row(ui, "Up and down sensitivity", speed, |ui| {
                slider(
                    ui,
                    &mut mapping.gyro_pitch,
                    MIN_GYRO_SPEED..=MAX_GYRO_SPEED,
                    5.0,
                    percent,
                    |rail| rail,
                    |field| field.suffix("%"),
                )
            });
        });
        if let Some(own) = own
            && !testing
        {
            // The layers under this one.
            let mut under = self.edit_layers();
            let pc = match self.controller_scope {
                ControllerScope::Game(_) => {
                    under.game.clear();
                    under.pc.get(&self.controller_key).cloned()
                }
                _ => {
                    under.pc.clear();
                    None
                }
            };
            let inherited = under.resolve(&self.controller_key, Some(&self.controller_mapping));
            let mut remaps = Remaps::Scope {
                layer: &mut layer,
                inherited: &inherited,
                pc: pc.as_ref(),
                own,
            };
            column(ui, SETTINGS_W, |ui| {
                found =
                    self.controller_editor
                        .show(ui, &mut remaps, pad, &self.controller_key, find);
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.label(
                    RichText::new(tr(
                        "Connect as, dead zones and motion follow the main settings. To change the controller type games see here, use Emulated controller.",
                    ))
                    .font(regular(text::LABEL))
                    .color(*ON_SURFACE_VARIANT),
                );
            });
            if layer != before {
                let key = self.controller_key.clone();
                if layer.is_empty() {
                    self.edit_maps.remove(&key);
                } else {
                    layer.set_name(&self.controller_mapping.name);
                    self.edit_maps.insert(key, layer);
                }
            }
        }
        // A paddle was pressed: its row, ready to open.
        if let Some(found) = found {
            found.request_focus();
            self.reveal(&found);
        }
    }

    /// A PC's details: its host software, its web UI where it has one, and the remote access
    /// check. What the PC can do decides what is shown, never its brand.
    pub(super) fn host_details(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        id: u64,
        commands: &mut Vec<Command>,
    ) {
        use crate::host_page::{CheckState, software_label, web_ui_url};
        let Some(host) = view.hosts.get(id) else {
            self.go(Screen::Hosts);
            return;
        };
        let caps = host
            .info
            .as_ref()
            .map_or(&nightjar_policy::http::HostCapabilities::UNKNOWN, |i| {
                &i.capabilities
            });
        let software = software_label(caps);
        let web_ui = web_ui_url(host);
        // "Open in browser" goes when the PC does: its focus, held or remembered, moves to the
        // check instead of nowhere.
        if !matches!(web_ui, Some(Ok(_)))
            && (self.focused_key.as_deref() == Some("web-ui")
                || self.restore_key.as_deref() == Some("web-ui"))
        {
            self.focused_key = None;
            self.restore_key = Some("remote-check".into());
        }
        let state = self.remote.state_for(id).cloned();
        let running = state == Some(CheckState::Running);
        column(ui, SETTINGS_W, |ui| {
            section(ui, "PC");
            value_row(ui, tr("Streaming app"), &software);
            value_row(ui, tr("Address"), host.connect_address());
            if host.reach == Reach::Offline
                && !host.checking
                && let Some(reason) = host.error.as_deref().filter(|s| !s.trim().is_empty())
            {
                let why = crate::unreachable::unreachable_text(reason);
                value_row(ui, tr("PC unreachable"), &why);
            }
            if let Some(gpu) = host
                .info
                .as_ref()
                .and_then(|info| info.gpu_type.as_deref())
                .filter(|gpu| !gpu.is_empty())
            {
                value_row(ui, tr("GPU"), gpu);
            }
            match &web_ui {
                None => {}
                // The last row of the PC's group.
                // No browser here (an Apple TV): the address, to open on another device.
                Some(Ok(url)) if !crate::device::HAS_BROWSER => {
                    value_row(ui, tr("The PC’s web UI"), url)
                }
                Some(Ok(url)) => {
                    // The address goes inside the card it belongs to, not loose under it.
                    let about = format!(
                        "{}
{url}",
                        tr(
                            "Manage the PC’s apps, paired devices and streaming settings in its web UI. Sign in with the web UI’s own account; pairing does not sign you in."
                        )
                    );
                    let button = row(ui, "The PC’s web UI", &about, |ui| {
                        quiet_button(ui, "Open in browser")
                    });
                    self.focus_item(&button, "web-ui", true);
                    if button.clicked() {
                        commands.push(Command::OpenWebUi(url.clone()));
                    }
                }
                // The PC has a web UI, but its saved address makes no link to it.
                Some(Err(why)) => {
                    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                    ui.label(
                        RichText::new(tr("The PC’s web UI"))
                            .font(semibold(text::BODY))
                            .color(ON_SURFACE),
                    );
                    ui.label(RichText::new(why).color(ERROR));
                }
            }
            if let Some(info) = host.info.as_ref() {
                self.frame_limiter_status(ui, info, caps);
            }
            section(ui, "Play away from home");
            // From another network what to do now, else whether the PC is ready for one.
            let away = host
                .away_advice
                // This one leads to this page, which says more.
                .filter(|advice| *advice != Advice::SetUpAtHome || host.away_readiness.is_none())
                .and_then(|_| super::pcs::offline_guidance(host))
                .or(host.away_readiness.map(super::pcs::away_readiness_words));
            if let Some(words) = away {
                ui.label(RichText::new(words).color(ON_SURFACE));
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            }
            if let Some(hint) = host.private_network_hint {
                use nightjar_policy::away::PrivateNetworkHint;
                ui.label(match hint {
                    PrivateNetworkHint::Pending => {
                        tr("A private network was still connecting. Check its status on the PC.")
                    }
                    PrivateNetworkHint::Shared => tr("This PC shared a private network address."),
                });
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            }
            // A quiet button: the web UI's above is the page's other action, and neither is the main one.
            let button = row(
                ui,
                "Remote access",
                "Checks whether this PC answers from the network you are on now, for example away from home. It does not start a stream.",
                |ui| {
                    if running {
                        quiet_button(ui, "Cancel")
                    } else {
                        quiet_button(ui, "Test this PC")
                    }
                },
            );
            self.focus_item(&button, "remote-check", !matches!(web_ui, Some(Ok(_))));
            if button.clicked() {
                if running {
                    self.remote.cancel();
                } else {
                    commands.push(Command::RemoteCheck(id));
                }
            }
            if state.is_some() {
                // What the check says keeps clear of the focus ring of its button over it.
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            }
            match &state {
                None => {}
                Some(CheckState::Running) => {
                    waiting_row(ui, tr("Checking your paired PC…"));
                }
                Some(CheckState::Cancelled) => {
                    ui.label(
                        RichText::new(tr(
                            "Test cancelled. No PC or network settings were changed.",
                        ))
                        .color(ON_SURFACE_VARIANT),
                    );
                }
                Some(CheckState::Done(report)) => {
                    remote_report(ui, report, host.path().filter(|p| *p != InternetPath::Lan))
                }
            }
            self.connection_address(ui, host, commands);
            if caps.has(nightjar_policy::http::Feature::SharedFolders) && self.has_files() {
                self.shared_folders(ui, id, commands);
            }
            if caps.has(nightjar_policy::http::Feature::StreamDvr)
                && caps.has(nightjar_policy::http::Feature::DvrDownload)
                && self.has_files()
            {
                self.dvr_clips_section(ui, host, id, commands);
            }
            if caps.has(nightjar_policy::http::Feature::Coop) {
                self.coop_sessions(ui, id, commands);
            }
        });
    }

    /// The details page's connection rows: the PC's own wake addresses, and the connection
    /// address (see `pinned_address`).
    pub(super) fn connection_address(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        commands: &mut Vec<Command>,
    ) {
        section(ui, "Connection");
        self.pinned_address(ui, host, commands);
        let own = &host.record.own_wake_macs;
        let listed = own.join(", ");
        let about = if own.is_empty() {
            en("MAC addresses of other adapters that can wake the PC")
        } else {
            listed.as_str()
        };
        let button = row(ui, "Other wake addresses", about, |ui| {
            quiet_button(ui, "Edit")
        });
        self.focus_item(&button, "wake-addresses", false);
        if button.clicked() {
            self.dialog = Dialog::WakeAddresses {
                host: host.id,
                text: own.join("\n"),
                invalid: false,
            };
            self.focus_dialog = true;
        }
    }

    /// Automatic, or one of the PC's known addresses to always connect through (Moonlight V+ PC's
    /// address pinning). Shown once the PC has more than one address, or while one is pinned.
    fn pinned_address(&mut self, ui: &mut Ui, host: &Host, commands: &mut Vec<Command>) {
        let record = &host.record;
        let known: Vec<&String> = std::iter::once(&record.address)
            .chain(&record.other_addresses)
            .collect();
        if known.len() < 2 && record.pinned_address.is_none() {
            return;
        }
        let pinned = record.pinned_address.clone();
        let mut choice = pinned.clone();
        let shown = pinned.clone().unwrap_or_else(|| tr("Automatic").to_owned());
        let chooser = row(
            ui,
            "Connection address",
            "Automatic tries the address that answered last, then the PC’s other addresses. Choose one to always connect through it.",
            |ui| {
                Combo::from_id_salt("pinned-address")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut choice, None, tr("Automatic"));
                        for address in &known {
                            ui.selectable_value(
                                &mut choice,
                                Some((*address).clone()),
                                address.as_str(),
                            );
                        }
                    })
                    .response
            },
        );
        self.focus_item(&chooser, "pinned-address", false);
        if choice != pinned {
            commands.push(Command::PinAddress {
                host: host.id,
                address: choice,
            });
        }
    }

    /// The details page's Nucleus Co-op sessions (Experimental): their players, free slots and
    /// this device's own seat, and a join that then streams the slot.
    pub(super) fn coop_sessions(&mut self, ui: &mut Ui, id: u64, commands: &mut Vec<Command>) {
        use crate::coop_page::{join_label, phase_text, slot_text};
        section(ui, "Co-op");
        let Some(open) = self.coop.state_for(id) else {
            let button = row(
                ui,
                "Co-op sessions",
                "Play a game together with other devices, each in its own copy of the game on this PC. Join a running session here, or start one with “<game> (Co-op)” in the library.",
                |ui| quiet_button(ui, "Show sessions"),
            );
            self.focus_instead(&button, "coop", &["coop-refresh", "coop-close"]);
            if button.clicked() {
                commands.push(Command::Coop(id));
            }
            if let Some(error) = self.coop.failure_for(id) {
                ui.label(RichText::new(error).color(ERROR));
            }
            return;
        };
        let mut join = None;
        let (refresh_button, close_button) = ui
            .horizontal_wrapped(|ui| {
                let refresh = ui
                    .add_enabled_ui(!open.loading, |ui| quiet_button(ui, "Refresh"))
                    .inner;
                (refresh, text_button(ui, "Close"))
            })
            .inner;
        let (refresh, close) = (refresh_button.clicked(), close_button.clicked());
        if open.loading || open.joining.is_some() {
            let doing = if open.joining.is_some() {
                tr("Joining…")
            } else {
                tr("Loading…")
            };
            waiting_row(ui, doing);
        }
        if let Some(error) = &open.error {
            ui.label(RichText::new(error).color(ERROR));
        }
        if let Some(done) = &open.done {
            ui.label(RichText::new(done).color(ON_SURFACE));
        }
        ui.add_space(6.0);
        if let Some(coop) = &open.coop {
            if !coop.available {
                let why = coop
                    .reason
                    .as_deref()
                    .unwrap_or_else(|| tr("The PC gave no reason."));
                ui.label(
                    RichText::new(trf(
                        "The PC cannot run co-op sessions right now: {}",
                        &[&why],
                    ))
                    .color(ERROR),
                );
            }
            if coop.available {
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        tr("The first device to join is Player 1."),
                        tr("Use the first controller on this device. Keyboard and mouse stay on the PC."),
                    ))
                    .font(regular(text::CAPTION))
                    .color(ON_SURFACE_VARIANT),
                );
            }
            if coop.available && coop.sessions.is_empty() {
                ui.label(RichText::new(tr("No co-op session is running. Start one with “<game> (Co-op)” in the library.")).color(ON_SURFACE_VARIANT));
            }
            for session in &coop.sessions {
                let facts = format!(
                    "{} · {}",
                    phase_text(session),
                    trf("Free slots: {}", &[&session.free_slots])
                );
                let players = |ui: &mut Ui| {
                    for player in &session.players {
                        let who = player.name.as_deref();
                        let words = slot_text(player.slot, who, player.you, player.away);
                        let ink = if player.you {
                            ON_SURFACE
                        } else {
                            ON_SURFACE_VARIANT
                        };
                        let words = RichText::new(words).font(regular(text::LABEL)).color(ink);
                        ui.label(words);
                    }
                    if let Some(why) = session.refusal.as_deref().filter(|_| !session.joinable) {
                        ui.label(RichText::new(why).color(ERROR));
                    }
                };
                let quiet = *ON_SURFACE_VARIANT;
                let asked = item_row(ui, &session.title, &facts, quiet, players, |ui| {
                    session.joinable
                        && ui
                            .add_enabled_ui(open.joining.is_none(), |ui| {
                                primary_button(ui, join_label(session))
                            })
                            .inner
                            .clicked()
                });
                if asked {
                    join = Some(session.id);
                }
            }
            if !coop.games.is_empty() {
                ui.add_space(crate::theme::plugin_metrics::gap(space::M));
                ui.label(
                    RichText::new(tr("Co-op games on this PC"))
                        .font(semibold(text::BODY))
                        .color(ON_SURFACE),
                );
                for game in &coop.games {
                    folder_line(
                        ui,
                        &game.title,
                        &trf("Up to {} players", &[&game.max_players]),
                        |ui| ui.label(String::new()),
                    );
                }
            }
        }
        self.focus_instead(
            &refresh_button,
            "coop-refresh",
            &["coop", "coop-refresh", "coop-close"],
        );
        self.focus_item(&close_button, "coop-close", false);
        if refresh {
            self.coop.refresh();
        } else if close {
            self.coop.close();
        } else if let Some(session) = join {
            self.coop.join(id, session);
        }
    }

    /// The details page's browser of the folders the PC shares with this device (Experimental).
    pub(super) fn shared_folders(&mut self, ui: &mut Ui, id: u64, commands: &mut Vec<Command>) {
        use crate::folders_page::{Place, size_text};
        use nightjar_policy::http::EntryKind;
        section(ui, "Shared folders");
        let Some(open) = self.folders.state_for(id) else {
            let button = row(
                ui,
                "Shared folders",
                "Browse the folders this PC shares with this device, download files from them and, with a write grant, upload to them. The PC opens them as the user signed in on it.",
                |ui| quiet_button(ui, "Browse"),
            );
            self.focus_instead(
                &button,
                "shared-folders",
                &["folders-refresh", "folders-close"],
            );
            if button.clicked() {
                commands.push(Command::SharedFolders(id));
            }
            if let Some(error) = self.folders.failure_for(id) {
                ui.label(RichText::new(error).color(ERROR));
            }
            return;
        };
        let busy = open.transfer.is_some();
        let (title, writable) = match &open.place {
            Place::Folders => (tr("Folders on this PC").to_owned(), false),
            Place::Dir { folder, path } if path.is_empty() => {
                (folder.name.clone(), folder.writable())
            }
            Place::Dir { folder, path } => (
                format!("{} / {}", folder.name, path.replace('/', " / ")),
                folder.writable(),
            ),
        };
        let (mut up, mut cancel) = (false, false);
        let mut enter_folder = None;
        let mut enter_dir = None;
        ui.label(
            RichText::new(&title)
                .font(semibold(text::BODY))
                .color(ON_SURFACE),
        );
        let (refresh_button, close_button) = ui
            .horizontal_wrapped(|ui| {
                if open.place != Place::Folders {
                    up = quiet_button(ui, "Up").clicked();
                }
                let refresh = quiet_button(ui, "Refresh");
                if writable
                    && ui
                        .add_enabled_ui(!busy, |ui| quiet_button(ui, "Upload a file"))
                        .inner
                        .clicked()
                {
                    commands.push(Command::FolderUpload(id));
                }
                (refresh, text_button(ui, "Close"))
            })
            .inner;
        let (refresh, close) = (refresh_button.clicked(), close_button.clicked());
        if open.loading {
            waiting_row(ui, tr("Loading…"));
        }
        if let Some(transfer) = &open.transfer {
            let (done, total) = transfer.progress.get();
            let template = if transfer.upload {
                en("Uploading {}: {} of {}")
            } else {
                en("Downloading {}: {} of {}")
            };
            let sizes = (size_text(done), size_text(total));
            let words = trf(template, &[&transfer.name, &sizes.0, &sizes.1]);
            let stays = tr("Leaving this page cancels the transfer.");
            let bar = |ui: &mut Ui| progress_bar(ui, done, total);
            cancel = item_row(ui, &words, stays, *ON_SURFACE_VARIANT, bar, |ui| {
                quiet_button(ui, "Cancel").clicked()
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        }
        if let Some(error) = &open.transfer_error {
            ui.label(RichText::new(error).color(ERROR));
        }
        if let Some(error) = &open.error {
            ui.label(RichText::new(error).color(ERROR));
        }
        if let Some(done) = &open.done {
            ui.label(RichText::new(done).color(ON_SURFACE));
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        match &open.place {
            Place::Folders => {
                if !open.loading && open.error.is_none() && open.folders.is_empty() {
                    ui.label(
                        RichText::new(tr("The PC shares no folders with this device."))
                            .color(ON_SURFACE_VARIANT),
                    );
                }
                for folder in &open.folders {
                    let access = if folder.writable() {
                        tr("Read and write")
                    } else {
                        tr("Read only")
                    };
                    if folder_line(ui, &folder.name, access, |ui| quiet_button(ui, "Open"))
                        .clicked()
                    {
                        enter_folder = Some(folder.clone());
                    }
                }
            }
            Place::Dir { .. } => {
                let entries = open
                    .entries
                    .as_ref()
                    .map_or(&[][..], |e| e.entries.as_slice());
                if !open.loading && open.error.is_none() && entries.is_empty() {
                    ui.label(RichText::new(tr("This folder is empty.")).color(ON_SURFACE_VARIANT));
                }
                for entry in entries {
                    match entry.kind {
                        EntryKind::Dir => {
                            if folder_line(ui, &entry.name, tr("Folder"), |ui| {
                                quiet_button(ui, "Open")
                            })
                            .clicked()
                            {
                                enter_dir = Some(entry.name.clone());
                            }
                        }
                        EntryKind::File => {
                            let download =
                                folder_line(ui, &entry.name, &size_text(entry.size), |ui| {
                                    ui.add_enabled_ui(!busy, |ui| quiet_button(ui, "Download"))
                                        .inner
                                });
                            if download.clicked() {
                                commands.push(Command::FolderDownload {
                                    host: id,
                                    name: entry.name.clone(),
                                    size: entry.size,
                                });
                            }
                        }
                        // A kind this version does not know: shown, not opened.
                        EntryKind::Unknown => {
                            folder_line(ui, &entry.name, tr("Neither a file nor a folder"), |ui| {
                                ui.label(String::new())
                            });
                        }
                    }
                }
            }
        }
        self.focus_instead(
            &refresh_button,
            "folders-refresh",
            &["shared-folders", "folders-refresh", "folders-close"],
        );
        self.focus_item(&close_button, "folders-close", false);
        if up {
            self.folders.up(id);
        } else if refresh {
            self.folders.list();
        } else if close {
            self.folders.close();
        } else if let Some(folder) = enter_folder {
            self.folders.enter_folder(id, folder);
        } else if let Some(name) = enter_dir {
            self.folders.enter_dir(id, &name);
        }
        if cancel {
            self.folders.cancel_transfer(id);
        }
    }

    /// Host Details browser of saved Stream DVR clips (strictly gated on `Feature::StreamDvr` +
    /// `Feature::DvrDownload`), with Save to device and host-control-gated Delete.
    pub(super) fn dvr_clips_section(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        id: u64,
        commands: &mut Vec<Command>,
    ) {
        use super::pcs::{format_clip_duration, format_clip_timestamp};
        use crate::folders_page::size_text;

        section(ui, en("Clips"));
        let Some(open) = self.dvr_clips.state_for(id) else {
            let button = row(
                ui,
                en("Clips"),
                en(
                    "Browse instant-replay clips and recordings saved on this PC, save them to this device, or delete older clips.",
                ),
                |ui| quiet_button(ui, "Browse"),
            );
            self.focus_instead(&button, "dvr-clips", &["clips-refresh", "clips-close"]);
            if button.clicked() {
                commands.push(Command::DvrClips(id));
            }
            if let Some(error) = self.dvr_clips.failure_for(id) {
                ui.label(RichText::new(error).color(ERROR));
            }
            return;
        };

        let can_delete = host.native.host_control();
        let busy_download = open.downloading.is_some();
        let busy_delete = open.deleting_id.is_some();
        let mut load_more = false;
        let mut save_target = None;
        let mut ask_delete = None;
        let mut cancel_delete = false;
        let mut confirm_delete = None;

        let (refresh_button, close_button) = ui
            .horizontal_wrapped(|ui| {
                let refresh = ui
                    .add_enabled_ui(!open.loading, |ui| quiet_button(ui, "Refresh"))
                    .inner;
                let close = text_button(ui, "Close");
                if open.quota_limit_bytes > 0 {
                    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                    ui.label(
                        RichText::new(format!(
                            "{} / {}",
                            size_text(open.quota_used_bytes),
                            size_text(open.quota_limit_bytes)
                        ))
                        .font(regular(text::CAPTION))
                        .color(ON_SURFACE_VARIANT),
                    );
                }
                (refresh, close)
            })
            .inner;
        let (refresh, close) = (refresh_button.clicked(), close_button.clicked());
        if open.loading {
            waiting_row(ui, tr("Loading…"));
        }
        if let Some(dl) = &open.downloading {
            let (done, total) = dl.progress.get();
            let sizes = (size_text(done), size_text(total));
            let words = trf(en("Saving {}: {} of {}"), &[&dl.title, &sizes.0, &sizes.1]);
            let bar = |ui: &mut Ui| progress_bar(ui, done, total);
            item_row(ui, &words, "", *ON_SURFACE_VARIANT, bar, |_| {});
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        }
        if let Some(error) = &open.action_error {
            ui.label(RichText::new(error).color(ERROR));
        }
        if let Some(error) = &open.error {
            ui.label(RichText::new(error).color(ERROR));
        }
        if let Some(done) = &open.done {
            ui.label(RichText::new(done).color(ON_SURFACE));
            // Neither a TV nor an iPhone has a file manager to show it in.
            let folder = open.saved.as_deref().and_then(std::path::Path::parent);
            if let Some(dir) = folder.filter(|_| !self.tv && !self.ios)
                && text_button(ui, "Open folder").clicked()
            {
                commands.push(Command::ShowFolder(dir.to_path_buf()));
            }
        }
        // iPhone and iPad: on to Photos, a message or another app.
        if let Some(saved) = open.saved.as_ref().filter(|_| self.ios)
            && quiet_button(ui, "Share").clicked()
        {
            commands.push(Command::ShareFile(saved.clone()));
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        if !open.loading && open.error.is_none() && open.clips.is_empty() {
            ui.label(
                RichText::new(tr(en("No clips saved on this PC yet."))).color(ON_SURFACE_VARIANT),
            );
        }
        for clip in &open.clips {
            let title = if clip.app_title.trim().is_empty() {
                tr("Desktop")
            } else {
                clip.app_title.as_str()
            };
            let duration = format_clip_duration(clip.duration_ms);
            let stamp = format_clip_timestamp(clip.created_unix_ms);
            let size = size_text(clip.size_bytes);
            let meta = if stamp.is_empty() {
                format!("{duration} · {size}")
            } else {
                format!("{duration} · {stamp} · {size}")
            };
            let confirming = open.confirm_delete_id.as_deref() == Some(clip.id.as_str());
            let _ = folder_line(ui, title, &meta, |ui| {
                ui.horizontal(|ui| {
                    let save_btn = ui
                        .add_enabled_ui(!busy_download, |ui| quiet_button(ui, en("Save to device")))
                        .inner;
                    if clicked_for(&save_btn, ("clip-save", &clip.id)) {
                        save_target = Some(clip.clone());
                    }
                    if can_delete {
                        // The question's first frame: its button stands where Delete was and has
                        // Delete's focus, so Cancel takes it. Neither a second press nor a
                        // double-click must lose the clip.
                        let asked = Id::unique("clip-delete-asked");
                        if confirming {
                            let fresh =
                                ui.data(|d| d.get_temp::<String>(asked)).as_ref() != Some(&clip.id);
                            let yes = ui
                                .add_enabled_ui(!busy_delete, |ui| {
                                    danger_button(ui, en("Confirm delete"))
                                })
                                .inner;
                            let no = text_button(ui, "Cancel");
                            name_for_item(ui, &yes, title);
                            let asked_this = clicked_for(&yes, ("clip-confirm", &clip.id));
                            let kept = clicked_for(&no, ("clip-keep", &clip.id));
                            if fresh {
                                ui.data_mut(|d| d.insert_temp(asked, clip.id.clone()));
                                if yes.has_focus() {
                                    no.request_focus();
                                }
                            } else if asked_this && !yes.double_clicked() {
                                confirm_delete = Some(clip.id.clone());
                            } else if kept {
                                if no.has_focus() {
                                    // Delete comes back in its place.
                                    yes.request_focus();
                                }
                                cancel_delete = true;
                            }
                        } else {
                            let del = ui
                                .add_enabled_ui(!busy_delete, |ui| text_button(ui, "Delete"))
                                .inner;
                            name_for_item(ui, &del, title);
                            if clicked_for(&del, ("clip-delete", &clip.id)) {
                                ui.data_mut(|d| d.remove::<String>(asked));
                                ask_delete = Some(clip.id.clone());
                            }
                        }
                    }
                    save_btn
                })
                .inner
            });
        }
        if open.next_cursor.is_some()
            && ui
                .add_enabled_ui(!open.loading, |ui| quiet_button(ui, en("Load more")))
                .inner
                .clicked()
        {
            load_more = true;
        }
        self.focus_instead(
            &refresh_button,
            "clips-refresh",
            &["dvr-clips", "clips-refresh", "clips-close"],
        );
        self.focus_item(&close_button, "clips-close", false);
        if refresh {
            self.dvr_clips.list(false);
        } else if load_more {
            self.dvr_clips.list(true);
        } else if close {
            self.dvr_clips.close();
        } else if let Some(clip) = save_target {
            self.dvr_clips.save_clip(id, &clip);
        } else if let Some(clip_id) = confirm_delete {
            self.dvr_clips.delete_clip(id, clip_id);
        } else if let Some(clip_id) = ask_delete {
            self.dvr_clips.request_confirm_delete(id, Some(clip_id));
        } else if cancel_delete {
            self.dvr_clips.request_confirm_delete(id, None);
        }
    }
}

/// A folder or file of the shared folder browser: its name as the PC spells it (never
/// translated), what it is, and its button.
pub(super) fn folder_line(
    ui: &mut Ui,
    name: &str,
    info: &str,
    control: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let response = item_row(ui, name, info, *ON_SURFACE_VARIANT, |_| {}, control);
    name_for_item(ui, &response, name);
    response
}

/// Tells a screen reader which row a button is for, where every row has the same ones. `name` is as
/// the PC or the player wrote it, never translated.
pub(super) fn name_for_item(ui: &Ui, button: &Response, name: &str) {
    if button.sense.senses_click() {
        ui.ctx()
            .accesskit_node_builder(button.id, |node| node.set_description(name));
    }
}

/// A row for something of the user's own (a file, a clip, a session): its name, which is never
/// translated, a line about it in `ink` with whatever goes `under` that, and its `control`. Rows one
/// after another share a surface, as settings do.
pub(super) fn item_row<R>(
    ui: &mut Ui,
    name: &str,
    line: &str,
    ink: Color32,
    under: impl FnOnce(&mut Ui),
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut out = None;
    group_row(ui, |ui| {
        let sharing = Sharing::of(ui, name, !line.is_empty());
        let words = |ui: &Ui, width: f32| {
            let mut lines = vec![WordLine::name(ui, name, width)];
            if !line.is_empty() {
                let font = regular(text::LABEL);
                lines.push(WordLine::new(ui, line, font, ink, width));
            }
            lines
        };
        out = Some(words_and_control(ui, &sharing, words, control));
        ui.spacing_mut().item_spacing.y = 2.0;
        under(ui);
    });
    out.expect("a row draws what it holds")
}

/// How far a transfer is: a thin ruby line on its track.
pub(super) fn progress_bar(ui: &mut Ui, done: u64, total: u64) {
    const WIDEST: f32 = 320.0;
    let fraction = (done as f64 / total.max(1) as f64).clamp(0.0, 1.0);
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    ui.scope(|ui| {
        ui.visuals_mut().extreme_bg_color = shade::TINT_TRACK_FILL.get();
        ui.add(
            egui::ProgressBar::new(fraction as f32)
                .desired_width(ui.available_width().min(WIDEST))
                .desired_height(4.0)
                .fill(*MOON),
        );
    });
}

/// What the remote access check found; an error as it came.
/// `internet` is the path to a PC reached over the internet without a VPN: the route the PC
/// reports is Tailscale's and says nothing of it.
pub(super) fn remote_report(
    ui: &mut Ui,
    report: &crate::host_page::Report,
    internet: Option<InternetPath>,
) {
    ui.label(RichText::new(tr(report.summary)).color(ON_SURFACE));
    if let Some(error) = &report.error {
        ui.label(RichText::new(error).color(ERROR));
    }
    if !report.verified {
        return;
    }
    if let Some(route) = report.route.filter(|_| internet.is_none()) {
        ui.add_space(6.0);
        ui.label(RichText::new(tr(route)).color(ON_SURFACE_VARIANT));
    }
    // What was measured, as one group of read-only rows under what the check says.
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    let unmeasured = || tr("Not measured").to_owned();
    let ms = |v: Option<f64>| v.map_or_else(unmeasured, |v| trf("{} ms", &[&format!("{v:.1}")]));
    value_row(
        ui,
        tr("Network path"),
        tr(internet.map_or(
            report.path.unwrap_or(en("Unavailable")),
            super::pcs::path_words,
        )),
    );
    value_row(ui, tr("HTTPS request average"), &ms(report.latency_ms));
    value_row(ui, tr("Jitter"), &ms(report.jitter_ms));
    value_row(
        ui,
        tr("Failed requests"),
        &report
            .loss_percent
            .map_or_else(unmeasured, |v| trf("{} %", &[&format!("{v:.0}")])),
    );
    ui.label(
        RichText::new(tr(
            "These are application-request measurements, not video packet loss or input latency.",
        ))
        .font(regular(text::CAPTION))
        .color(ON_SURFACE_VARIANT),
    );
}
