//! Profile selection, saved stream settings and optional screen and network rules.

use super::shortcut_pages::with_more;
use super::*;
use crate::network_types::Kind;

fn network_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Mobile => tr("Mobile or metered"),
        Kind::HomeWifi => tr("Home Wi-Fi"),
        Kind::Wifi => tr("Other Wi-Fi"),
        Kind::Other => tr("Ethernet or other network"),
    }
}

/// A group's heading with one muted line under it: the current screen or connection.
fn profile_section(ui: &mut Ui, title: &str, description: &str) {
    ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(tr(title))
                .font(bold(text::SECTION))
                .color(ON_SURFACE),
        );
        ui.label(
            RichText::new(description)
                .font(regular(text::LABEL))
                .color(ON_SURFACE_VARIANT),
        );
    });
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
}

/// A saved name or screen label is user data. Translate only the static labels at the call site.
/// Give long choices room and stack both columns before they can overlap on a small window.
fn profile_row<R>(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    current: bool,
    controls: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut result = None;
    group_row(ui, |ui| {
        let sharing = Sharing::of(ui, title, true);
        let words = |ui: &Ui, width: f32| {
            // The one in use says so in full ink.
            let detail = if current {
                WordLine::new(ui, detail, semibold(text::LABEL), *ON_SURFACE, width)
            } else {
                WordLine::muted(ui, detail, width)
            };
            vec![WordLine::name(ui, title, width), detail]
        };
        result = Some(words_and_control(ui, &sharing, words, controls));
    });
    result.expect("profile row drawn")
}

fn profile_control(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    control: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let response = profile_row(ui, tr(title), tr(detail), false, control);
    name_for_readers(ui, &response, title, detail);
    response
}

fn profile_choice(
    ui: &mut Ui,
    id: &str,
    entries: &[crate::config::Profile],
    selected: &mut Option<u64>,
    fallback: &str,
) -> Response {
    let name = entries
        .iter()
        .find(|p| Some(p.id) == *selected)
        .map_or(tr(fallback), |p| p.name.as_str());
    // Beside the words the lists are all as wide as each other, under them as wide as the row.
    let width = if ui.layout().prefer_right_to_left() {
        300.0
    } else {
        ui.spacing().combo_width
    };
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    let response = Combo::from_id_salt(id)
        .selected_text(name)
        .width(width)
        .show_ui(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.set_max_width(width);
            ui.selectable_value(selected, None, tr(fallback));
            for profile in entries {
                ui.selectable_value(selected, Some(profile.id), &profile.name);
            }
        })
        .response;
    response.on_hover_text(name)
}

impl Launcher {
    pub(super) fn profiles_match_search(&self) -> bool {
        // Profiles is no setting, so "Customized only" leaves it out.
        if !self.settings_view.searching() || self.settings_view.customized_only {
            return false;
        }
        let mut labels = vec![
            tr("Profiles"),
            tr("Custom settings and profiles"),
            tr("Manage profiles"),
            tr("Saved profiles"),
            tr("Active profile"),
            tr("New profile"),
        ];
        if !self.tv {
            labels.extend([
                tr("External display profile (HDMI)"),
                tr("Network choices"),
                tr("Other Wi-Fi"),
                tr("Choose automatically"),
            ]);
            if self.ssid_supported || !self.profiles.home_wifi.is_empty() {
                labels.push(tr("Home Wi-Fi"));
            }
            if self.profiles.screen.is_some() {
                labels.push(tr("Profile for this screen"));
            }
        }
        labels.extend(
            self.profiles
                .entries
                .iter()
                .map(|profile| profile.name.as_str()),
        );
        settings_search::rank(&Query::new(&self.settings_view.query), "", &labels, &[]).is_some()
    }

    pub(in crate::ui) fn profiles_page(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        self.close_row_menu_on_arrival();
        // As wide as the settings' rows.
        if !cfg!(target_os = "tvos") {
            ui.set_max_width(
                ui.available_width()
                    .min(design_tokens::LAYOUT_SETTINGS_MAX_WIDTH),
            );
        }
        let returning = self
            .settings_view
            .profile_editor
            .take()
            .map(|(id, query, customized)| {
                self.settings_view.query = query;
                self.settings_view.set_customized_only(customized);
                id
            })
            .filter(|&id| self.profiles.entries.iter().any(|p| p.id == id));
        let network = self.network.kind(&self.profiles.home_wifi);
        let selected = self.profiles.selected(network);
        let selected_name = selected.map_or(tr("Main settings"), |id| {
            self.profiles
                .entries
                .iter()
                .find(|p| p.id == id)
                .map_or(tr("Missing profile, using defaults"), |p| p.name.as_str())
        });
        let summary = trf(
            "Your next stream uses {} with any custom PC and game settings.",
            &[&selected_name],
        );
        let new = ui
            .horizontal_wrapped(|ui| {
                let width = ui.available_width().min(SETTINGS_W);
                let button_width = Size::CONTROL.width(ui, true, tr("New profile"));
                let room = width - button_width - ui.spacing().item_spacing.x;
                let text_width = if room >= 240.0 { room } else { width };
                ui.vertical(|ui| {
                    ui.set_width(text_width);
                    let intro = self.profiles.entries.is_empty() && !self.tv;
                    if !intro && room >= 240.0 {
                        let height = ui
                            .painter()
                            .layout(
                                summary.clone(),
                                semibold(text::BODY),
                                *ON_SURFACE,
                                text_width,
                            )
                            .size()
                            .y;
                        ui.add_space(((Size::CONTROL.height - height) / 2.0).max(0.0));
                    }
                    ui.label(
                        RichText::new(summary)
                            .font(semibold(text::BODY))
                            .color(ON_SURFACE),
                    );
                    if intro {
                        ui.label(
                            RichText::new(tr("Different settings for different networks."))
                                .font(regular(text::LABEL))
                                .color(ON_SURFACE_VARIANT),
                        );
                    }
                });
                button(
                    ui,
                    Some(Icon::Plus),
                    tr("New profile"),
                    Tone::Primary,
                    Size::CONTROL,
                )
            })
            .inner;
        self.focus_item(
            &new,
            "new-profile",
            returning.is_none() && self.profiles.entries.is_empty(),
        );
        if new.clicked() {
            self.ask(Dialog::ProfileName {
                id: None,
                name: String::new(),
                settings: Overrides::default(),
                error: None,
            });
        }
        let mut dirty = false;
        if !self.profiles.entries.is_empty() {
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            let before = self.profiles.active_choice();
            let mut choice = before;
            let active = profile_control(
                ui,
                en("Active profile"),
                en("Settings you leave unchanged use your defaults."),
                |ui| {
                    profile_choice(
                        ui,
                        "active-profile",
                        &self.profiles.entries,
                        &mut choice,
                        en("Main settings"),
                    )
                },
            );
            self.focus_item(&active, "active-profile", returning.is_none());
            if choice != before {
                self.profiles.choose(choice);
                dirty = true;
            }
            if !self.tv {
                let mut external = self.profiles.external;
                profile_control(
                    ui,
                    en("External display profile (HDMI)"),
                    en(
                        "New streams use this profile while connected. Unplug to return to your previous profile.",
                    ),
                    |ui| {
                        profile_choice(
                            ui,
                            "external-profile",
                            &self.profiles.entries,
                            &mut external,
                            en("Off"),
                        )
                    },
                );
                if external != self.profiles.external {
                    self.profiles.bind_external(external);
                    dirty = true;
                }
            }
            section(ui, "Saved profiles");
            dirty |= self.saved_profiles(ui, selected, returning, commands);
        }
        // Neither TV app reports a screen or network for automatic profile selection.
        if !self.tv {
            if let Some(screen) = self
                .profiles
                .screen
                .clone()
                .filter(|_| !self.profiles.entries.is_empty())
            {
                let display = if screen.name.chars().all(|c| c.is_ascii_digit()) {
                    trf("Display: {}", &[&screen.name])
                } else {
                    trf("Nightjar is on {}.", &[&screen.name])
                };
                profile_section(ui, en("This screen"), &display);
                let kept = self.profiles.for_screen();
                let mut chosen = kept;
                profile_control(
                    ui,
                    en("Profile for this screen"),
                    en(
                        "The external display profile takes priority over this screen’s profile, which takes priority over network choices.",
                    ),
                    |ui| {
                        profile_choice(
                            ui,
                            "screen-profile",
                            &self.profiles.entries,
                            &mut chosen,
                            en("Follow the network choices"),
                        )
                    },
                );
                if chosen != kept {
                    if let Some(id) = chosen {
                        self.profiles.keep_for_screen(id, Some(&screen));
                    } else if let Some(id) = kept {
                        self.profiles.keep_for_screen(id, None);
                    }
                    dirty = true;
                }
            }
            let mut network_label = if let Some(error) = &self.network.error {
                format!("{} · {error}", tr("Network details unavailable"))
            } else {
                let mut label = network_name(network).to_owned();
                if self.network.wifi && self.network.ssid.is_none() {
                    label.push_str(" · ");
                    label.push_str(tr("Wi-Fi name unavailable"));
                }
                label
            };
            if self.network.link_mbps > 0 {
                network_label.push_str(" · ");
                network_label.push_str(&trf("Link speed: {} Mbps", &[&self.network.link_mbps]));
            }
            profile_section(ui, en("Network choices"), &network_label);
            dirty |= self.profile_rules(ui);
            dirty |= self.mobile_limit(ui);
        }
        if dirty {
            commands.push(Command::SaveProfiles);
            ui.ctx().request_repaint();
        }
    }

    fn saved_profiles(
        &mut self,
        ui: &mut Ui,
        selected: Option<u64>,
        returning: Option<u64>,
        commands: &mut Vec<Command>,
    ) -> bool {
        #[derive(Clone, Copy)]
        enum Do {
            Forget,
            Rename,
            Duplicate,
            Delete,
        }
        let mut return_focus = None;
        let mut rows = Vec::new();
        for profile in &self.profiles.entries {
            let id = profile.id;
            let current = selected == Some(id);
            let mut state = if current {
                tr("Active for new streams")
            } else {
                tr("Saved profile")
            }
            .to_owned();
            if current
                && self.profiles.active_choice() != selected
                && self.profiles.for_screen().is_none()
            {
                state.push_str(" · ");
                state.push_str(network_name(self.network.kind(&self.profiles.home_wifi)));
            }
            if let Some(screen) = &profile.display_matcher {
                state.push_str(" · ");
                state.push_str(&trf("Kept for {}", &[&screen.name]));
            }
            let more = |ui: &mut Ui| more_button(ui, Id::unique(("profile-more", id)), &state);
            let edit = |ui: &mut Ui| {
                button_with(
                    ui,
                    Some(Id::unique(("profile-edit", id))),
                    Some(Icon::Pencil),
                    tr("Edit"),
                    None,
                    Tone::Quiet,
                    Size::CONTROL,
                )
            };
            let (edit, more) = profile_row(ui, &profile.name, &state, current, |ui| {
                with_more(ui, Some(more), edit)
            });
            let more = more.expect("asked for");
            if edit.clicked() {
                commands.push(Command::ProfileSettings(id));
            }
            for (response, label) in [(&edit, tr("Edit")), (&more, tr("More"))] {
                ui.ctx().accesskit_node_builder(response.id, |node| {
                    node.set_label(format!("{label}, {}", profile.name));
                    node.set_description(state.as_str());
                });
            }
            rows.push((profile.clone(), more));
            if returning == Some(id) {
                return_focus = Some(edit);
            }
        }
        let mut chosen = None;
        for (profile, more) in rows {
            // Rename, Duplicate and Delete give the focus back to the menu they were chosen from.
            self.focus_item(&more, &format!("profile-more:{}", profile.id), false);
            let mut acts = Vec::new();
            if profile.display_matcher.is_some() {
                acts.push(RowAct::new(Do::Forget, Icon::Monitor, en("Forget screen")));
            }
            acts.push(RowAct::new(Do::Rename, Icon::Pencil, en("Rename")));
            acts.push(RowAct::new(Do::Duplicate, Icon::Plus, en("Duplicate")));
            acts.push(RowAct::new(Do::Delete, Icon::Trash, en("Delete")).danger());
            if let Some(act) = self.row_menu(ui, &more, &acts) {
                chosen = Some((profile, act));
            }
        }
        if let Some(edit) = return_focus {
            self.focus_screen = false;
            edit.request_focus();
            self.reveal(&edit);
        }
        let Some((profile, act)) = chosen else {
            return false;
        };
        let (id, name) = (profile.id, profile.name);
        let dialog = match act {
            Do::Forget => {
                self.profiles.keep_for_screen(id, None);
                return true;
            }
            Do::Rename => Dialog::ProfileName {
                id: Some(id),
                name,
                settings: Overrides::default(),
                error: None,
            },
            Do::Duplicate => Dialog::ProfileName {
                id: None,
                name: String::new(),
                settings: profile.settings,
                error: None,
            },
            Do::Delete => Dialog::DeleteProfile { id, name },
        };
        self.ask(dialog);
        false
    }

    fn profile_rules(&mut self, ui: &mut Ui) -> bool {
        let before = self.profiles.automatic;
        profile_control(
            ui,
            en("Choose automatically"),
            en("Select a profile when a stream starts on this network."),
            |ui| toggle(ui, &mut self.profiles.automatic),
        );
        let mut dirty = before != self.profiles.automatic;
        if !self.profiles.automatic {
            return dirty;
        }
        if !self.profiles.entries.is_empty() {
            for (id, title, selected) in [
                (
                    "mobile-profile",
                    en("Mobile or metered"),
                    &mut self.profiles.mobile,
                ),
                ("home-profile", en("Home Wi-Fi"), &mut self.profiles.home),
                ("wifi-profile", en("Other Wi-Fi"), &mut self.profiles.wifi),
            ] {
                if id == "home-profile" && !self.ssid_supported {
                    continue;
                }
                let before_rule = *selected;
                profile_control(
                    ui,
                    title,
                    en("An unset rule follows your active profile."),
                    |ui| {
                        profile_choice(
                            ui,
                            id,
                            &self.profiles.entries,
                            selected,
                            en("Active profile"),
                        )
                    },
                );
                dirty |= *selected != before_rule;
            }
        }
        dirty |= self.home_wifi(ui);
        dirty
    }

    fn home_wifi(&mut self, ui: &mut Ui) -> bool {
        let mut dirty = false;
        let detail = if self.ssid_supported {
            en("Home Wi-Fi names stay on this device. Names are case-sensitive.")
        } else if self.ios {
            en("Wi-Fi name unavailable; using the other Wi-Fi profile.")
        } else {
            en(
                "macOS restricts Wi-Fi network names (SSIDs) without Location Services permission, so Wi-Fi connections match Other Wi-Fi instead of Home Wi-Fi.",
            )
        };
        group_row(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(tr("Wi-Fi name"))
                        .font(semibold(text::BODY))
                        .color(ON_SURFACE),
                );
                ui.label(
                    RichText::new(tr(detail))
                        .font(regular(text::LABEL))
                        .color(ON_SURFACE_VARIANT),
                );
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.add_enabled_ui(self.ssid_supported, |ui| dirty |= self.add_home_wifi(ui));
                if self.ssid_supported && self.wants_text_pad() {
                    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                    text_pad(ui, &mut self.home_wifi_name, Some(32));
                }
            });
        });
        let wifi_before = self.profiles.home_wifi.len();
        self.profiles.home_wifi.retain(|name| {
            !profile_row(ui, name, tr("Home Wi-Fi"), false, |ui| {
                let remove = quiet_button(ui, "Remove");
                ui.ctx().accesskit_node_builder(remove.id, |node| {
                    node.set_label(format!("{}, {name}", tr("Remove")));
                });
                remove.clicked()
            })
        });
        dirty |= self.profiles.home_wifi.len() != wifi_before;

        dirty
    }

    /// The field for a home network's name with Add, and the network this device is on now.
    fn add_home_wifi(&mut self, ui: &mut Ui) -> bool {
        let mut dirty = false;
        let keys_on_screen = self.wants_text_pad();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::S);
            let add_w = Size::CONTROL.width(ui, false, tr("Add")) + ui.spacing().item_spacing.x;
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.home_wifi_name)
                    .desired_width((ui.available_width() - add_w - 24.0).clamp(112.0, 280.0))
                    .margin(Margin::symmetric(12, 14))
                    .hint_text(tr("Wi-Fi name"))
                    .char_limit(32),
            );
            ui.ctx()
                .accesskit_node_builder(edit.id, |node| node.set_label(tr("Wi-Fi name")));
            if keys_on_screen {
                pad_field(ui, &edit);
            }
            // Trimmed, so a name typed with stray spaces is added as it will be matched, and
            // Enter in the field adds it as the button does.
            let name = self.home_wifi_name.trim().to_owned();
            let room = self.profiles.home_wifi.len() < 50;
            let valid = self.ssid_supported
                && !name.is_empty()
                && name.len() <= 32
                && !self.profiles.home_wifi.contains(&name)
                && room;
            let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let add = ui.add_enabled_ui(valid, |ui| quiet_button(ui, "Add")).inner;
            if (valid && add.clicked()) || (valid && submitted) {
                self.profiles.home_wifi.push(name);
                self.home_wifi_name.clear();
                dirty = true;
            }
            if self.ssid_supported
                && let Some(ssid) = &self.network.ssid
            {
                let new = room && !self.profiles.home_wifi.contains(ssid);
                let current = ui
                    .add_enabled_ui(new, |ui| quiet_button(ui, "Add current Wi-Fi"))
                    .inner;
                if new && current.clicked() {
                    self.profiles.home_wifi.push(ssid.clone());
                    dirty = true;
                }
            }
        });
        dirty
    }

    fn mobile_limit(&mut self, ui: &mut Ui) -> bool {
        let mut dirty = false;
        let before_limit = self.profiles.mobile_limit_kbps;
        let limit_resp = profile_control(
            ui,
            en("Mobile data bitrate limit"),
            en(
                "This limit also applies to metered Wi-Fi and Ethernet, including streams with custom settings. Set it to 0 for no limit.",
            ),
            |ui| {
                let mut mbps = f64::from(self.profiles.mobile_limit_kbps) / 1000.0;
                let response = step_value(ui, &mut mbps, 0.0..=500.0, 1.0, |d| {
                    d.speed(0.1)
                        .max_decimals(3)
                        .suffix(" Mbps")
                        .clamp_existing_to_range(false)
                });
                if response.changed() {
                    self.profiles.mobile_limit_kbps = (mbps * 1000.0).round() as u32;
                }
                response
            },
        );
        let drag_dirty_id = Id::unique("mobile-limit-drag-dirty");
        let limit_edited = self.profiles.mobile_limit_kbps != before_limit || limit_resp.changed();
        if limit_resp.dragged() {
            if limit_edited {
                ui.ctx().data_mut(|d| d.insert_temp(drag_dirty_id, true));
            }
        } else {
            let was_dragging = ui.ctx().data_mut(|d| {
                let had = d.get_temp::<bool>(drag_dirty_id).unwrap_or(false);
                d.remove::<bool>(drag_dirty_id);
                had
            });
            if was_dragging || limit_edited {
                dirty = true;
            }
        }
        dirty
    }
}
