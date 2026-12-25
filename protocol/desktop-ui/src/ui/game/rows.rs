//! How a game streams, as rows on one surface: its settings, controller and profile, what leaving does,
//! hiding it, a link or a shortcut to it, and the same game elsewhere.

use super::*;

/// A row's inner margin, across and down.
const ROW_PAD: f32 = 18.0;
const ROW_V_PAD: f32 = 11.0;

impl Launcher {
    /// The rows: stream settings and the controller, what happens on leaving, hiding, and the same game on
    /// other PCs.
    pub(super) fn game_rows(
        &self,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        update: Option<console::UpdateLine>,
        sources: &[Source<'_>],
    ) -> Vec<GameRow> {
        use nightjar_policy::launch::{self, InputOnlyBlocker};
        let classic = state.classic.as_ref();
        let kind = self.network.kind(&self.profiles.home_wifi);
        let mut settings = host
            .record
            .settings(&self.profiles.settings(&self.settings, kind));
        let own = classic.and_then(|a| host.record.app_settings(&a.uuid, a.id));
        if let Some(overrides) = own {
            settings = overrides.apply(&settings);
        }
        let (w, h, fps, kbps) = stream_mode(&settings, self.display);
        let mut summary = console::stream_summary(w, h, fps, kbps);
        if !settings.emulated_controller.is_empty()
            && !settings.emulated_controller.eq_ignore_ascii_case("auto")
        {
            summary.push_str(" \u{b7} ");
            summary.push_str(crate::ui::settings::emulated_controller_name(
                &settings.emulated_controller,
            ));
        }
        if let Some(profile) = self
            .profiles
            .selected(kind)
            .and_then(|id| self.profiles.entries.iter().find(|p| p.id == id))
        {
            summary.push_str(" \u{b7} ");
            summary.push_str(&profile.name);
        }
        for from in summary_sources(
            self.profiles.profile(kind),
            host.record.settings.as_ref(),
            own,
        ) {
            summary.push_str(" \u{b7} ");
            summary.push_str(&from);
        }
        let scope = if own.is_some_and(|values| !values.is_empty()) {
            Some(tr("Custom overrides for this game"))
        } else if host
            .record
            .settings
            .as_ref()
            .is_some_and(|values| !values.is_empty())
        {
            Some(tr("Uses settings for this PC"))
        } else if self.profiles.profile(kind).is_none() {
            Some(tr("Uses the default settings"))
        } else {
            // The profile name and individual sources are already in the summary.
            None
        };
        // Whose settings they are is the first to go where the line has no room.
        let brief = scope.map(|_| summary.clone());
        if let Some(scope) = scope {
            summary = format!("{scope} \u{b7} {summary}");
        }
        let mut rows = vec![GameRow {
            key: "settings".into(),
            label: tr("Stream settings").to_owned(),
            sub: Some((summary, *ON_SURFACE_VARIANT)),
            brief,
            said: None,
            enabled: classic.is_some(),
            act: classic.map_or(RowAct::Nothing, |app| RowAct::Settings(app.clone())),
        }];
        // First, under Play: the line over the title says what waits.
        if update.is_some_and(console::UpdateLine::can_start)
            && host.info.as_ref().is_some_and(|info| {
                info.capabilities
                    .has(nightjar_policy::http::Feature::GameUpdates)
            })
        {
            let row = GameRow {
                key: "update".into(),
                label: tr("Update now").to_owned(),
                sub: None,
                brief: None,
                said: update.map(update_words),
                enabled: true,
                act: RowAct::Update { app: game.app_id },
            };
            rows.insert(0, row);
        }
        // The controller's settings hold for every game, so its editor opens in Settings.
        let parts = tr("Sticks, triggers, motion, vibration and buttons");
        rows.push(GameRow {
            key: "controller-editor".into(),
            label: tr("Controller").to_owned(),
            sub: Some((tr("Applies to every game").to_owned(), *ON_SURFACE_VARIANT)),
            brief: None,
            said: Some(format!("{} \u{b7} {parts}", tr("Applies to every game"))),
            enabled: true,
            act: RowAct::ControllerEditor,
        });
        if !self.profiles.entries.is_empty() {
            // A profile kept for this screen decides as a network choice does.
            let decided = self.profiles.for_screen().is_some()
                || self.profiles.automatic
                    && match kind {
                        crate::network_types::Kind::Mobile => self.profiles.mobile,
                        crate::network_types::Kind::HomeWifi => self.profiles.home,
                        crate::network_types::Kind::Wifi => self.profiles.wifi,
                        crate::network_types::Kind::Other => None,
                    }
                    .is_some();
            let shown = if decided {
                self.profiles.selected(kind)
            } else {
                self.profiles.active
            };
            let name = self
                .profiles
                .entries
                .iter()
                .find(|p| Some(p.id) == shown)
                .map_or(tr("Main settings"), |p| p.name.as_str())
                .to_owned();
            rows.push(GameRow {
                key: "profile".into(),
                label: tr("Active profile").to_owned(),
                sub: Some((name, *ON_SURFACE_VARIANT)),
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::Profile { decided },
            });
        }
        if let Some(app) = classic
            && launch::offers_quit_on_leave(
                host.paired(),
                policy_control(app.control),
                policy_role(app.role(false)),
            )
        {
            let on = host.record.quits_on_leave(&app.uuid, app.id);
            rows.push(GameRow {
                key: "quit-on-leave".into(),
                label: tr("Quit game when I leave").to_owned(),
                sub: Some((
                    if on {
                        tr("On · Unsaved progress may be lost when you leave.")
                    } else {
                        tr("Off · You can resume if the PC keeps the session open.")
                    }
                    .to_owned(),
                    *ON_SURFACE_VARIANT,
                )),
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::QuitOnLeave {
                    uuid: app.uuid.clone(),
                    id: app.id,
                    on,
                },
            });
        }
        let this = GameTarget::Library {
            app: game.app_id,
            favourite: false,
        };
        if self.offers_pictures()
            && let Some(of) = picture_of(host, this, sources, false)
        {
            rows.push(GameRow {
                key: "picture".into(),
                label: tr("Choose picture").to_owned(),
                sub: Some((tr("Only on this device").to_owned(), *ON_SURFACE_VARIANT)),
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::Picture(Box::new(of)),
            });
        }
        // A TV hides games from the menu: its page is low.
        if !host.record.unique_id.is_empty() && !self.tv {
            let on = console::is_hidden(source, &game.install_id, game.app_id, &self.hidden_games);
            rows.push(GameRow {
                key: "hide".into(),
                label: tr("Hide game").to_owned(),
                sub: None,
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::Hide {
                    games: hide_keys_of(host, this, sources),
                    on,
                },
            });
        }
        if self.play_links
            && host.paired()
            && let Some(chosen) = open_game_of(host, this, &self.favourites)
        {
            let note = if cfg!(target_os = "ios") {
                tr(
                    "Opens this game’s page in Nightjar. For an icon on the Home Screen, paste it into Open URLs in the Shortcuts app and choose Add to Home Screen.",
                )
            } else {
                tr(
                    "Opens this game’s page in Nightjar, from a note or another app. One press on Play then starts it.",
                )
            };
            rows.push(GameRow {
                key: "copy-link".into(),
                label: tr("Copy link").to_owned(),
                sub: Some((note.to_owned(), *ON_SURFACE_VARIANT)),
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::CopyLink(chosen),
            });
        }
        if self.game_shortcuts
            && host.paired()
            && !host.record.unique_id.is_empty()
            && let Some(app) = classic
        {
            let note = if cfg!(windows) {
                tr("On your desktop. It wakes the PC first if needed.")
            } else {
                tr("In your app menu. It wakes the PC first if needed.")
            };
            rows.push(GameRow {
                key: "shortcut".into(),
                label: tr("Create shortcut").to_owned(),
                sub: Some((note.to_owned(), *ON_SURFACE_VARIANT)),
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::Shortcut(app.clone()),
            });
        }
        if let Some(app) = classic
            && let Some(blocker) =
                small_stream_offer(host, app, state.resumes, self.settings.input_only_any_host)
        {
            let (note, ink) = match blocker {
                Some(InputOnlyBlocker::Pair) => (tr("Pair with this PC first").to_owned(), *ERROR),
                Some(InputOnlyBlocker::ViewPermission) => (
                    tr("Allow viewing streams for this device on the PC").to_owned(),
                    *ERROR,
                ),
                Some(InputOnlyBlocker::InputPermission) => (
                    tr("Allow input for this device on the PC").to_owned(),
                    *ERROR,
                ),
                None => (
                    trf(
                        "Video still streams at the smallest size, about {} Mbit/s ({} MB an hour), but isn’t shown",
                        &[
                            &format!("{:.1}", f64::from(launch::estimated_kbps()) / 1000.0),
                            &launch::estimated_megabytes_per_hour().to_string(),
                        ],
                    ),
                    *ON_SURFACE_VARIANT,
                ),
            };
            rows.push(GameRow {
                key: "input-only".into(),
                label: tr("Input-only").to_owned(),
                sub: Some((note, ink)),
                brief: None,
                said: None,
                enabled: blocker.is_none() && state.can_play,
                act: RowAct::InputOnly {
                    app: app.id,
                    resume: state.resumes,
                },
            });
        }
        // Hidden or not: the other PCs' copies are named either way.
        let merged = self.library.get(sources, &self.hidden_games);
        let others = merged
            .all()
            .iter()
            .find(|e| {
                e.copies
                    .iter()
                    .any(|c| c.host == host.id && c.app_id == game.app_id)
            })
            .map(|e| {
                e.copies
                    .iter()
                    .filter(|c| !(c.host == host.id && c.app_id == game.app_id))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for copy in others {
            let same_pc = copy.host == host.id;
            let where_name = if same_pc {
                copy.store_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        (!copy.title.is_empty() && copy.title != game.title)
                            .then_some(copy.title.as_str())
                    })
                    .unwrap_or(copy.host_name.as_str())
                    .to_owned()
            } else {
                copy.host_name.clone()
            };
            // A copy there that is not installed opens, but says so first.
            let name = if copy.installed {
                where_name
            } else {
                trf("{}, not installed", &[&where_name])
            };
            let label = if same_pc {
                tr("Another copy")
            } else {
                tr("Also on")
            }
            .to_owned();
            rows.push(GameRow {
                key: format!("copy:{}:{}", copy.host, copy.app_id),
                label,
                sub: Some((name, *ON_SURFACE_VARIANT)),
                brief: None,
                said: None,
                enabled: true,
                act: RowAct::Copy {
                    host: copy.host,
                    app: copy.app_id,
                },
            });
        }
        rows
    }

    /// The rows on one surface, down the column.
    pub(super) fn paint_rows(
        &mut self,
        ui: &mut Ui,
        rows: &[GameRow],
        host: &Host,
        commands: &mut Vec<Command>,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        for row in rows {
            let response = self.paint_row(ui, row);
            self.focus_item(&response, &row.key, false);
            if response.clicked() {
                self.press_row(ui.ctx(), row, host, commands);
            }
            if matches!(row.act, RowAct::Profile { decided: false }) {
                self.pick_profile(&response, commands);
            }
        }
    }

    /// One row: what it is, a line about it, and its switch or a chevron. All of it is the target.
    fn paint_row(&self, ui: &mut Ui, row: &GameRow) -> Response {
        const CHEVRON: f32 = 18.0;
        const LINE_GAP: f32 = 1.0;
        let switch = vec2(t::SIZE_SWITCH_W, t::SIZE_SWITCH_H);
        let width = ui.available_width();
        let trailing = match (row.switch(), &row.act) {
            (Some(_), _) => switch.x,
            (None, RowAct::Nothing) => 0.0,
            (None, _) => CHEVRON - 4.0,
        };
        let room = (width - 2.0 * ROW_PAD - trailing - space::L).max(40.0);
        let ink = if row.enabled { *ON_SURFACE } else { *OUTLINE };
        let set = |words: &str, font: egui::FontId, line: f32, ink: Color32, rows: usize| {
            let format = egui::TextFormat {
                font_id: font,
                color: ink,
                line_height: Some(line),
                ..Default::default()
            };
            let mut job = egui::text::LayoutJob::single_section(words.to_owned(), format);
            job.wrap.max_width = room;
            job.wrap.max_rows = rows;
            job.wrap.overflow_character = Some('\u{2026}');
            ui.painter().layout_job(job)
        };
        let name_font = semibold(t::TYPE_BODY_SIZE);
        let label = set(&row.label, name_font, t::TYPE_BODY_LINE, ink, 2);
        let sub = row.sub.as_ref().map(|(words, ink)| {
            let line = |words: &str| {
                let font = regular(t::TYPE_SUB_SIZE);
                set(words, font, t::TYPE_SUB_LINE, *ink, usize::MAX)
            };
            let whole = line(words);
            match &row.brief {
                Some(brief) if whole.rows.len() > 1 => line(brief),
                _ => whole,
            }
        });
        let words_h = label.size().y + sub.as_ref().map_or(0.0, |s| s.size().y + LINE_GAP);
        let least = if self.tv {
            t::SIZE_ROW_HEIGHT_TV
        } else {
            t::SIZE_ROW_HEIGHT
        };
        let height = (words_h + 2.0 * ROW_V_PAD).max(least);
        let rect = surface_row(ui, height, ROW_PAD);
        let id = Id::unique(("game-row", &row.key));
        let sense = if row.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let mut response = ui.interact(rect, id, sense);
        if row.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        response.widget_info(|| match row.switch() {
            Some(on) => egui::WidgetInfo::selected(egui::Role::Switch, row.enabled, on, &row.label),
            None => egui::WidgetInfo::labeled(egui::Role::Button, row.enabled, &row.label),
        });
        let said = row
            .said
            .as_deref()
            .or(row.sub.as_ref().map(|(words, _)| words.as_str()));
        if let Some(said) = said {
            name_for_readers(ui, &response, &row.label, said);
        }
        let ctx = ui.ctx();
        let feel = glass::feel(ctx, &response, 1.0, 1.0);
        let r = f32::from(radius::CONTROL);
        let inner = rect.shrink2(vec2(4.0, 4.0));
        let mut out = Vec::new();
        if row.enabled {
            paint_lift(&mut out, ctx, inner, r, feel.lift);
        }
        let left = rect.left() + ROW_PAD;
        let top = rect.center().y - words_h / 2.0;
        let below = top + label.size().y + LINE_GAP;
        out.push(Shape::galley(pos2(left, top), label, ink));
        if let Some(sub) = sub {
            out.push(Shape::galley(pos2(left, below), sub, ink));
        }
        let end = pos2(rect.right() - ROW_PAD, rect.center().y);
        if let Some(on) = row.switch() {
            let track = Rect::from_min_size(end - vec2(switch.x, switch.y / 2.0), switch);
            let along = widgets::switch_along(ctx, id, on);
            switch_shapes(&mut out, ctx, track, along);
        } else if let Some(mark) = row.mark() {
            let glyph =
                Rect::from_center_size(end + vec2(4.0 - CHEVRON / 2.0, 0.0), Vec2::splat(CHEVRON));
            let ink = if row.enabled {
                *ON_SURFACE_VARIANT
            } else {
                *OUTLINE
            };
            out.extend(icons::shapes(mark, glyph, ink));
        }
        ui.painter().extend(out);
        if let Some(bounds) = focus_bounds(ui.ctx(), inner, &response) {
            let mut ring = Vec::new();
            glass::focus(&mut ring, ui.ctx(), bounds, r, false);
            // Over the row under it, which is drawn later.
            glass::defer_focused(ui, ring);
        }
        response
    }

    fn press_row(
        &mut self,
        ctx: &egui::Context,
        row: &GameRow,
        host: &Host,
        commands: &mut Vec<Command>,
    ) {
        use nightjar_policy::ui_feedback_contract::Event as FeedbackEvent;
        let felt = match &row.act {
            RowAct::QuitOnLeave { .. } | RowAct::Hide { .. } => Some(FeedbackEvent::Toggle),
            RowAct::InputOnly { .. } => Some(FeedbackEvent::LaunchStart),
            RowAct::Nothing => None,
            _ => Some(FeedbackEvent::Confirm),
        };
        if let Some(felt) = felt {
            super::feedback_hook::report(ctx, felt);
        }
        match &row.act {
            RowAct::Settings(app) => commands.push(Command::AppSettings {
                host: host.id,
                app: app.clone(),
            }),
            RowAct::QuitOnLeave { uuid, id, on } => commands.push(Command::SetQuitOnLeave {
                host: host.id,
                uuid: uuid.clone(),
                id: *id,
                enabled: !on,
            }),
            RowAct::Hide { games, on } => commands.push(Command::SetHidden {
                games: games.clone(),
                hidden: !on,
            }),
            RowAct::InputOnly { app, resume } => commands.push(Command::LaunchInputOnly {
                host: host.id,
                app: *app,
                resume: *resume,
            }),
            RowAct::CopyLink(game) => commands.push(Command::CopyPlayLink(game.clone())),
            RowAct::Picture(of) => {
                if let Some(dialog) = self.picture_dialog((**of).clone()) {
                    self.ask(dialog);
                }
            }
            RowAct::Shortcut(app) => commands.push(Command::CreateShortcut {
                host: host.id,
                app: app.clone(),
            }),
            RowAct::Update { app } => commands.push(Command::UpdateGame {
                host: host.id,
                app: *app,
            }),
            RowAct::Copy { host, app } => self.go(Screen::Game {
                host: *host,
                app: *app,
            }),
            RowAct::Profile { decided } => {
                if *decided {
                    self.open(Screen::Profiles);
                }
            }
            RowAct::ControllerEditor => self.open_settings_section(en("Controller")),
            RowAct::Nothing => {}
        }
    }

    /// The list of profiles under their row: a click opens it, a pick is what the Profiles page's Active
    /// profile does.
    fn pick_profile(&mut self, row: &Response, commands: &mut Vec<Command>) {
        let active = self.profiles.active;
        let own = self.profiles.entries.iter();
        let choices: Vec<(Option<u64>, String)> =
            std::iter::once((None, tr("Main settings").to_owned()))
                .chain(own.map(|p| (Some(p.id), p.name.clone())))
                .collect();
        let mut picked = None;
        let _ = egui::Popup::menu(row).show(|ui| {
            for (id, name) in choices {
                if ui.selectable_label(active == id, name).clicked() {
                    picked = Some(id);
                }
            }
        });
        if let Some(id) = picked
            && id != active
        {
            self.profiles.active = id;
            commands.push(Command::SaveProfiles);
        }
    }
}
