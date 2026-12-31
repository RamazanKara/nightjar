//! Presets, Android's one-tap sets of resolution, frame rate and bitrate, as cards that say what each
//! sets. A press on one shows every value it changes beside the present one, with Apply and Cancel;
//! afterwards, and after "Reset stream settings", Undo takes the stream settings back as they were, until
//! one of them changes or the page is left. The preset the settings match is marked, else the value reads Custom. An Apple TV on a TV that
//! shows 120 Hz has two more ([`presets::TvPreset`]).
//!
//! The player's own profiles stand before them (nightjar#524): one press puts a profile in use, another
//! turns it off. One card at most is marked, as a preset applied takes the profile out of use.

use super::*;

/// What a preset replaces: [`choices::PRESET_KEYS`] and the switch that goes with V-Sync.
const CHANGES: [&str; 11] = [
    "width",
    "height",
    "native_scale",
    "fps",
    "bitrate_kbps",
    "vrr",
    "vrr_tear_free",
    "vsync",
    "upscaling",
    "frame_pacing",
    "fractional_vsync",
];

impl PresetCard {
    /// The settings the card replaces.
    fn changes(self) -> &'static [&'static str] {
        match self {
            Self::Shared(_) => &CHANGES,
            Self::Tv(_) => &choices::TV_PRESET_KEYS,
        }
    }
}

/// What "Reset stream settings" replaces (`simple_apply`).
const RESET: [&str; 17] = [
    "width",
    "height",
    "native_scale",
    "fps",
    "bitrate_kbps",
    "lower_bitrate",
    "adaptive_quality",
    "codec",
    "hdr",
    "vrr",
    "vrr_tear_free",
    "vsync",
    "fractional_vsync",
    "frame_pacing",
    "simple_smoothness",
    "simple_picture",
    "simple_hdr",
];

/// The values in the comparison, each with whether it shows unchanged too.
const LINES: [(&str, &str, bool); 8] = [
    ("width", en("Resolution"), true),
    ("fps", en("Frame rate"), true),
    ("bitrate_kbps", en("Bitrate"), true),
    ("frame_pacing", en("Frame pacing"), true),
    ("vrr", en("Variable refresh rate"), true),
    ("vsync", en("V-Sync"), false),
    ("fractional_vsync", en("Fractional V-Sync"), false),
    ("upscaling", en("Upscaling"), false),
];

/// What an Apple TV's own preset sets besides, shown where it changes.
const TV_LINES: [(&str, &str, bool); 6] = [
    ("codec", en("Video codec"), false),
    ("hdr", en("HDR"), false),
    ("sdr_10bit", en("10-bit SDR color"), false),
    ("prefer_yuv444", en("4:4:4 full color"), false),
    ("frame_generation", en("Frame generation"), false),
    ("frame_warp", en("Frame Warp"), false),
];

/// What "Save as a profile" keeps, row by row: what decides the picture and how smoothly it runs.
const SAVED: [&[&str]; 16] = [
    &["width", "height", "native_scale"],
    &["fps"],
    &["bitrate_kbps"],
    &["lower_bitrate"],
    &["adaptive_quality"],
    &["codec"],
    &["hdr"],
    &["sdr_10bit"],
    &["prefer_yuv444"],
    &["upscaling"],
    &["vrr", "vrr_tear_free"],
    &["vsync"],
    &["fractional_vsync"],
    &["frame_pacing"],
    &["frame_generation"],
    &["frame_warp"],
];

/// A card: a profile of the player's own, or a preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Own(u64),
    Preset(PresetCard),
}

/// The focus key of a profile's card.
pub(in crate::ui) fn own_key(profile: u64) -> String {
    Choice::Own(profile).key()
}

impl Choice {
    fn key(self) -> String {
        match self {
            Self::Own(id) => format!("preset-own-{id}"),
            Self::Preset(preset) => preset.key().to_owned(),
        }
    }
}

/// The cards' state between frames.
#[derive(Default)]
pub(in crate::ui) struct PresetCards {
    /// The preset whose values show beside the present ones.
    pub(in crate::ui) draft: Option<PresetCard>,
    undo: Option<Undo>,
    /// The comparison came or went, and what the focus and the page go to with it.
    land: Option<Land>,
    /// The frame the cards were last drawn in.
    drawn: u64,
}

struct Undo {
    /// The values the preset replaced.
    before: Overrides,
    /// The stream settings as the preset left them.
    after: (u64, u64),
    custom: (Option<Screen>, Option<Screen>),
    /// None: "Reset stream settings".
    preset: Option<PresetCard>,
    /// The profile in use before, and the one still in use afterwards, which a rule chose.
    profile: (Option<u64>, Option<u64>),
}

impl Undo {
    fn changes(&self) -> &'static [&'static str] {
        self.preset.map_or(&RESET, PresetCard::changes)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Land {
    /// The page follows to the comparison; the focus goes to Apply where a key opened it.
    Apply {
        focus: bool,
    },
    Undo,
    Card(Choice),
}

impl PresetCards {
    /// Escape or B while the comparison shows: it goes, and nothing changed.
    pub(super) fn cancel(&mut self) -> bool {
        let Some(preset) = self.draft.take() else {
            return false;
        };
        self.land = Some(Land::Card(Choice::Preset(preset)));
        true
    }

    /// The way back from "Reset stream settings" just came: the focus goes there.
    pub(in crate::ui) fn lands_on_undo(&self) -> bool {
        self.undo.is_some() && self.land == Some(Land::Undo)
    }

    /// The cards were last drawn in a frame before `frame`: another section, a search, the list or another
    /// page is there instead. A comparison goes with them, as nothing out of sight may answer to Back, and
    /// so does the way back.
    pub(super) fn leave_before(&mut self, frame: u64) {
        if self.drawn < frame {
            *self = Self::default();
        }
    }
}

/// A value now and with the preset.
struct Line {
    name: &'static str,
    now: String,
    then: String,
}

/// A card's words, laid out for its width.
struct Card {
    choice: Choice,
    lines: Vec<std::sync::Arc<egui::Galley>>,
}

const PAD: Vec2 = vec2(14.0, 12.0);
const GAP: f32 = space::S;
/// The room of the mark on the card the settings match.
const MARK: f32 = 18.0;

impl Launcher {
    /// The settings the next stream takes, before a PC's or game's own.
    fn next_stream_settings(&self) -> Settings {
        self.profile_values()
            .map_or_else(|| self.settings.clone(), |profile| profile.shown())
    }

    fn preset_lines(&self, preset: PresetCard, vrr_capable: bool) -> Vec<Line> {
        let present = self.next_stream_settings();
        let profile = self.active_profile().map(|p| Line {
            name: en("Active profile"),
            now: p.name.clone(),
            then: tr("Main settings").to_owned(),
        });
        let mut then = self.settings.clone();
        preset.apply(&mut then, self.display.reported_refresh_hz());
        let value = |key: &str, s: &Settings| {
            // None of these names a controller's button.
            let style = crate::glyphs::Style::Xbox;
            value_text_for(key, s, &self.display, style, self.tv)
        };
        let own = (profile.is_some() || matches!(preset, PresetCard::Tv(_))).then_some(TV_LINES);
        let lines = LINES
            .into_iter()
            .chain(own.into_iter().flatten())
            .filter(|&(key, ..)| key != "vrr" || vrr_capable)
            .filter_map(|(key, name, always)| {
                let (now, then) = (value(key, &present), value(key, &then));
                (always || now != then).then_some(Line { name, now, then })
            });
        profile.into_iter().chain(lines).collect()
    }

    /// A screen or network rule decides the profile: a card leads to Profiles, where the rule is, as the
    /// profile's row on a game's page does.
    pub(in crate::ui) fn profile_decided(&self) -> bool {
        self.profiles
            .automatic_choice(self.network.kind(&self.profiles.home_wifi))
            .is_some()
    }

    /// The cards, and under them the comparison or the way back. `brief` leaves out what Quick settings has
    /// no room for. True asks for the Profiles page.
    pub(super) fn presets_row(
        &mut self,
        ui: &mut Ui,
        brief: bool,
        commands: &mut Vec<Command>,
    ) -> bool {
        let frame = ui.ctx().cumulative_frame_nr();
        let in_use = self.active_profile().map(|p| (p.id, p.name.clone()));
        let cards = &mut self.settings_view.presets;
        // Back on the page after another one.
        cards.leave_before(frame.saturating_sub(1));
        cards.drawn = frame;
        if cards.undo.as_ref().is_some_and(|undo| {
            undo.after != self.settings.keys_digest(undo.changes())
                || undo.profile.1 != in_use.as_ref().map(|(id, _)| *id)
        }) {
            cards.undo = None;
        }
        let vrr_capable = self.vrr_capable();
        let (chosen, value) = if let Some((id, name)) = in_use {
            (Some(Choice::Own(id)), name)
        } else {
            let preset = presets::chosen(&preset_current(
                &self.settings,
                vrr_capable,
                self.display.reported_refresh_hz(),
            ))
            .map(PresetCard::Shared)
            .or_else(|| {
                self.tv_preset_cards()
                    .find(|card| self.has_values_of(*card))
            });
            (
                preset.map(Choice::Preset),
                preset.map_or_else(|| tr("Custom").to_owned(), PresetCard::value),
            )
        };
        // Quick settings starts on the one in use, so that a controller changes it with one press.
        let arrives =
            self.focus_screen && self.restore_key.is_none() || self.settings_view.focus_rows;
        if brief && arrives && self.settings_view.presets.land.is_none() {
            self.focus_screen = false;
            self.settings_view.focus_rows = false;
            let first = chosen.or_else(|| self.own_cards().first().map(|card| card.0));
            let first = first.or_else(|| self.built_in_cards().first().map(|card| card.0));
            self.settings_view.presets.land = first.map(Land::Card);
        }
        let mut profiles = false;
        group_row(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(
                RichText::new(tr("Presets"))
                    .font(semibold(text::BODY))
                    .color(ON_SURFACE),
            );
            // No preset: the settings are the player's own.
            let words = RichText::new(value.as_str());
            ui.label(if chosen.is_some() {
                words.font(regular(text::CAPTION)).color(ON_SURFACE_VARIANT)
            } else {
                words.font(semibold(text::CAPTION)).color(ON_SURFACE)
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            let caption = |ui: &mut Ui, words: &str| {
                ui.label(
                    RichText::new(tr(words))
                        .font(semibold(text::CAPTION))
                        .color(ON_SURFACE_VARIANT),
                );
                ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
            };
            let own = self.own_cards();
            if !own.is_empty() {
                caption(ui, en("Your profiles"));
                profiles |= self.preset_grid(ui, own, chosen, brief, commands);
                ui.add_space(crate::theme::plugin_metrics::gap(space::M));
                caption(ui, en("Built-in presets"));
            }
            let built_in = self.built_in_cards();
            profiles |= self.preset_grid(ui, built_in, chosen, brief, commands);
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            if let Some(preset) = self.settings_view.presets.draft {
                self.preset_comparison(ui, preset, vrr_capable, commands);
            } else if self.settings_view.presets.undo.is_some() {
                self.preset_undo(ui, commands);
            }
            let hint = match chosen {
                Some(Choice::Own(_)) if !self.profile_decided() => {
                    Some(tr("Choose the active profile again to turn it off."))
                }
                _ if brief => None,
                _ => Some(tr(
                    "Native suits games. Desktop text suits reading and work; for sharper colored text, also turn on 4:4:4 full color where available.",
                )),
            };
            if let Some(hint) = hint {
                ui.label(
                    RichText::new(hint)
                        .font(regular(text::CAPTION))
                        .color(ON_SURFACE_VARIANT),
                );
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            profiles |= self.preset_actions(ui);
        });
        profiles
    }

    /// "Save as a profile…" and the way to the Profiles page, where profiles are edited.
    fn preset_actions(&mut self, ui: &mut Ui) -> bool {
        let size = self.preset_button();
        let (mut save, mut manage) = (None, None);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(GAP);
            save = Some(quiet_sized(ui, tr("Save as a profile…"), size));
            manage = (!self.profiles.entries.is_empty())
                .then(|| quiet_sized(ui, tr("Manage profiles"), size));
        });
        let save = save.expect("drawn");
        self.focus_item(&save, "preset-save", false);
        if let Some(manage) = &manage {
            self.focus_item(manage, "preset-profiles", false);
        }
        if save.clicked() {
            let mut settings = Overrides::default();
            settings.capture(&self.next_stream_settings(), &self.saved_keys());
            self.ask(Dialog::ProfileName {
                id: None,
                name: String::new(),
                settings,
                error: None,
            });
        }
        manage.is_some_and(|manage| manage.clicked())
    }

    /// [`SAVED`] without the rows this device has not.
    fn saved_keys(&self) -> Vec<&'static str> {
        let offered = |row: &str| {
            super::rows::page_offers(Screen::ProfileSettings(0), row)
                && !super::rows::hidden_here(self.tv, self.apple_tv, self.ios, row)
                && (row != "vrr" || self.vrr_offered())
        };
        let rows = SAVED.into_iter().filter(|row| offered(row[0]));
        rows.flatten().copied().collect()
    }

    fn own_cards(&self) -> Vec<(Choice, String, Settings)> {
        let own = self.profiles.entries.iter();
        own.map(|p| {
            let settings = p.settings.apply(&self.settings);
            (Choice::Own(p.id), p.name.clone(), settings)
        })
        .collect()
    }

    fn built_in_cards(&self) -> Vec<(Choice, String, Settings)> {
        Preset::ALL
            .into_iter()
            // An Apple TV runs on mains power: nothing for Battery saver to save.
            .filter(|preset| !(cfg!(target_os = "tvos") && *preset == Preset::BatterySaver))
            .map(PresetCard::Shared)
            .chain(self.tv_preset_cards())
            .map(|preset| {
                let mut settings = self.settings.clone();
                preset.apply(&mut settings, self.display.reported_refresh_hz());
                let name = tr(preset.label()).to_owned();
                (Choice::Preset(preset), name, settings)
            })
            .collect()
    }

    /// The Apple TV's own presets the connected TV can show.
    fn tv_preset_cards(&self) -> impl Iterator<Item = PresetCard> + Clone + use<> {
        TvPreset::ALL
            .into_iter()
            .zip(self.tv_presets)
            .filter_map(|(preset, shows)| shows.then_some(PresetCard::Tv(preset)))
    }

    fn has_values_of(&self, card: PresetCard) -> bool {
        let mut target = self.settings.clone();
        card.apply(&mut target, self.display.reported_refresh_hz());
        let keys = card.changes();
        self.settings.keys_digest(keys) == target.keys_digest(keys)
    }

    /// True asks for the Profiles page.
    fn preset_grid(
        &mut self,
        ui: &mut Ui,
        offered: Vec<(Choice, String, Settings)>,
        chosen: Option<Choice>,
        brief: bool,
        commands: &mut Vec<Command>,
    ) -> bool {
        let mut profiles = false;
        let decided = self.profile_decided();
        let draft = self.settings_view.presets.draft.map(Choice::Preset);
        let width = ui.available_width();
        let per_line = match width {
            w if w >= 520.0 => 3,
            w if w >= 280.0 => 2,
            _ => 1,
        };
        let each = (width - GAP * (per_line - 1) as f32) / per_line as f32;
        let room = each - 2.0 * PAD.x;
        // One size for all the names: the smaller one where a name would need a second line.
        let fits = |(_, name, _): &(Choice, String, Settings)| {
            ui.painter()
                .layout_no_wrap(name.clone(), semibold(text::CONTROL), Color32::PLACEHOLDER)
                .size()
                .x
                <= room
        };
        let name_font = semibold(if offered.iter().all(fits) {
            text::CONTROL
        } else {
            text::LABEL
        });
        let cards: Vec<Card> = offered
            .into_iter()
            .map(|(choice, name, s)| {
                let (w, h, fps, _) = stream_mode(&s, self.display);
                let picture = format!("{w} × {h} · {}", trf("{} fps", &[&fps]));
                let pacing = tr(s.frame_pacing.label());
                let line = |words: &str, font, ink, room| {
                    ui.painter().layout(words.to_owned(), font, ink, room)
                };
                let quiet = *ON_SURFACE_VARIANT;
                let mut lines = vec![
                    line(&name, name_font.clone(), *ON_SURFACE, room),
                    line(&picture, regular(text::CAPTION), quiet, room - MARK - 4.0),
                ];
                if !brief {
                    lines.push(line(pacing, regular(text::CAPTION), quiet, room));
                }
                Card { choice, lines }
            })
            .collect();
        let tall = |card: &Card| {
            let words: f32 = card.lines.iter().map(|l| l.size().y).sum();
            words + 2.0 * PAD.y + 2.0 * (card.lines.len() - 1) as f32
        };
        let least = if self.tv { 88.0 } else { 72.0 };
        let words = cards.iter().map(tall).fold(0.0, f32::max);
        let height = words.max(least);
        // The same for every card, so that the names of a line stand level.
        let inset = PAD.y + (height - words) / 2.0;
        let lines = cards.len().div_ceil(per_line);
        let all = lines as f32 * (height + GAP) - GAP;
        let (rect, _) = ui.allocate_exact_size(vec2(width, all), Sense::hover());
        let keys = !matches!(self.input_source, crate::input_source::InputSource::None);
        for (n, card) in cards.into_iter().enumerate() {
            let at = Rect::from_min_size(
                rect.min
                    + vec2(
                        (n % per_line) as f32 * (each + GAP),
                        (n / per_line) as f32 * (height + GAP),
                    ),
                vec2(each, height),
            );
            let choice = card.choice;
            let key = choice.key();
            let name = card.lines[0].text().to_owned();
            let said: Vec<&str> = card.lines[1..].iter().map(|line| line.text()).collect();
            let said = said.join(", ");
            let current = draft.or(chosen) == Some(choice);
            let response = ui
                .interact(at, Id::unique(key.as_str()), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, current, &name)
            });
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_description(said));
            paint_card(
                ui,
                at,
                inset,
                &response,
                card,
                current,
                chosen == Some(choice),
            );
            self.focus_item(&response, &key, false);
            let view = &mut self.settings_view.presets;
            if view.land == Some(Land::Card(choice)) {
                view.land = None;
                response.request_focus();
            }
            if !response.clicked() {
                continue;
            }
            match choice {
                _ if decided => profiles = true,
                // The one in use changes nothing. Undo stays for when this is closed again.
                Choice::Preset(preset) => {
                    view.draft = (chosen != Some(choice)).then_some(preset);
                    let focus =
                        keys && response.has_focus() && !ui.input(|i| i.pointer.any_released());
                    view.land = view.draft.map(|_| Land::Apply { focus });
                }
                Choice::Own(id) => {
                    view.draft = None;
                    self.profiles.choose((chosen != Some(choice)).then_some(id));
                    commands.push(Command::SaveProfiles);
                }
            }
        }
        profiles
    }

    /// Every value `preset` sets beside the present one.
    fn preset_comparison(
        &mut self,
        ui: &mut Ui,
        preset: PresetCard,
        vrr_capable: bool,
        commands: &mut Vec<Command>,
    ) {
        const ARROW: f32 = 16.0;
        let lines = self.preset_lines(preset, vrr_capable);
        let width = ui.available_width();
        let quiet = *ON_SURFACE_VARIANT;
        let laid = |words: &str, font, ink| {
            ui.painter()
                .layout(words.to_owned(), font, ink, width - ARROW - GAP)
        };
        let laid: Vec<_> = lines
            .iter()
            .map(|line| {
                let changes = line.now != line.then;
                (
                    laid(tr(line.name), regular(text::LABEL), quiet),
                    changes.then(|| laid(&line.now, regular(text::LABEL), quiet)),
                    if changes {
                        laid(&line.then, semibold(text::LABEL), *ON_SURFACE)
                    } else {
                        laid(&line.then, regular(text::LABEL), quiet)
                    },
                )
            })
            .collect();
        let names = laid.iter().map(|l| l.0.size().x).fold(0.0, f32::max)
            + crate::theme::plugin_metrics::gap(space::L);
        let step = GAP + ARROW + GAP;
        let old = |l: &Option<std::sync::Arc<egui::Galley>>| {
            l.as_ref().map_or(0.0, |old| old.size().x + step)
        };
        // The names have a column of their own where all the values fit beside it.
        let beside = laid
            .iter()
            .all(|(_, now, then)| names + old(now) + then.size().x <= width);
        let id = Id::unique("settings-preset-comparison");
        for (n, ((name, now, then), line)) in laid.into_iter().zip(&lines).enumerate() {
            let row = 24.0;
            let stacked = !beside && old(&now) + then.size().x > width;
            let height = match (beside, stacked) {
                (true, _) => row,
                (false, false) => 2.0 * row - 2.0,
                (false, true) => 3.0 * row - 4.0,
            };
            let (at, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            ui.interact(at, id.with(n), Sense::hover()).widget_info(|| {
                let name = tr(line.name);
                let said = if line.now == line.then {
                    format!("{name}: {}", line.then)
                } else {
                    format!("{name}: {} → {}", line.now, line.then)
                };
                egui::WidgetInfo::labeled(egui::Role::Label, true, said)
            });
            let put = |galley: std::sync::Arc<egui::Galley>, x: f32, line: f32| {
                let y = at.top() + (line + 0.5) * row - galley.size().y / 2.0;
                let end = x + galley.size().x;
                ui.painter()
                    .galley(Pos2::new(at.left() + x, y), galley, *ON_SURFACE);
                end
            };
            put(name, 0.0, 0.0);
            let (mut x, mut line) = if beside { (names, 0.0) } else { (0.0, 0.9) };
            if let Some(now) = now {
                x = put(now, x, line) + GAP;
                if stacked {
                    (x, line) = (0.0, 1.8);
                }
                let center = Pos2::new(at.left() + x + ARROW / 2.0, at.top() + (line + 0.5) * row);
                let arrow = Rect::from_center_size(center, Vec2::splat(ARROW));
                icons::paint(ui.painter(), Icon::Right, arrow, quiet);
                x += ARROW + GAP;
            }
            put(then, x, line);
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        let size = self.preset_button();
        let (mut apply, mut cancel) = (None, None);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = crate::theme::plugin_metrics::gap(space::M);
            let id = Id::unique("settings-preset-apply");
            let words = tr("Apply");
            apply = Some(button_with(
                ui,
                Some(id),
                None,
                words,
                None,
                Tone::Primary,
                size,
            ));
            cancel = Some(quiet_sized(ui, tr("Cancel"), size));
        });
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        let (apply, cancel) = (apply.expect("drawn"), cancel.expect("drawn"));
        // The focus skips the comparison on its way here, so the button says it.
        let said = lines
            .iter()
            .filter(|line| line.now != line.then)
            .map(|line| format!("{}: {} → {}", tr(line.name), line.now, line.then));
        let said = said.collect::<Vec<_>>().join(", ");
        ui.ctx().accesskit_node_builder(apply.id, |node| {
            node.set_label(format!("{}: {}", tr("Apply"), tr(preset.label())));
            node.set_description(said);
        });
        self.focus_item(&apply, "preset-apply", false);
        self.focus_item(&cancel, "preset-cancel", false);
        if let Some(Land::Apply { focus }) = self.settings_view.presets.land {
            self.settings_view.presets.land = None;
            if focus {
                apply.request_focus();
            }
            self.reveal(&apply);
        }
        if cancel.clicked() {
            let view = &mut self.settings_view.presets;
            view.cancel();
            // A pointer leaves no focus behind.
            if !cancel.has_focus() {
                view.land = None;
            }
        } else if apply.clicked() {
            let hz = self.display.reported_refresh_hz();
            self.replace_stream_settings(Some(preset), commands, |s| preset.apply(s, hz));
            self.settings_view.presets.land = apply.has_focus().then_some(Land::Undo);
        }
    }

    /// Replaces the main settings with `preset`'s, or with the recommended ones, and takes the profile in
    /// use out of it, as its values would stand over the new ones. Undo brings both back.
    fn replace_stream_settings(
        &mut self,
        preset: Option<PresetCard>,
        commands: &mut Vec<Command>,
        apply: impl FnOnce(&mut Settings),
    ) {
        let in_use = |l: &Self| l.active_profile().map(|p| p.id);
        let mut undo = Undo {
            before: Overrides::default(),
            after: (0, 0),
            custom: (self.custom_size.take(), self.custom_fps.take()),
            preset,
            profile: (in_use(self), None),
        };
        undo.before.capture(&self.settings, undo.changes());
        if undo.profile.0.is_some() && !self.profile_decided() {
            self.profiles.choose(None);
            commands.push(Command::SaveProfiles);
        }
        apply(&mut self.settings);
        undo.after = self.settings.keys_digest(undo.changes());
        undo.profile.1 = in_use(self);
        let view = &mut self.settings_view.presets;
        view.draft = None;
        view.undo = Some(undo);
        commands.push(Command::SaveSettings);
    }

    /// "Reset stream settings", with the way back at the top of Quick settings.
    pub(super) fn reset_with_undo(
        &mut self,
        ctx: &egui::Context,
        commands: &mut Vec<Command>,
        apply: impl FnOnce(&mut Settings),
    ) {
        self.replace_stream_settings(None, commands, apply);
        self.settings_view.open(QUICK_SETTINGS);
        let view = &mut self.settings_view.presets;
        view.land = Some(Land::Undo);
        // From the search the cards come with the next frame: what they hold is not another page's.
        view.drawn = ctx.cumulative_frame_nr();
    }

    fn preset_undo(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let size = self.preset_button();
        let mut button = None;
        ui.horizontal(|ui| {
            // The words stand level with the button after them.
            ui.set_min_height(size.height);
            ui.spacing_mut().item_spacing.x = GAP;
            let (mark, _) = ui.allocate_exact_size(Vec2::splat(MARK), Sense::hover());
            icons::paint(ui.painter(), Icon::Check, mark, *ON_SURFACE);
            let words = RichText::new(tr("Applied"))
                .font(semibold(text::LABEL))
                .color(ON_SURFACE);
            let words = ui.label(words);
            ui.ctx().accesskit_node_builder(words.id, |node| {
                node.set_live(egui::accesskit::Live::Polite);
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            button = Some(quiet_sized(ui, tr("Undo"), size));
        });
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        let button = button.expect("drawn");
        self.focus_item(&button, "preset-undo", false);
        let view = &mut self.settings_view.presets;
        if view.land == Some(Land::Undo) {
            view.land = None;
            button.request_focus();
        }
        if button.clicked()
            && let Some(undo) = view.undo.take()
        {
            let card = undo.preset.map(Choice::Preset);
            let card = card.or(undo.profile.0.map(Choice::Own));
            if button.has_focus() {
                view.land = card.map(Land::Card);
                if card.is_none() {
                    self.restore_key = Some(STREAM_RESET_LINK.to_owned());
                }
            }
            self.settings = undo.before.apply(&self.settings);
            (self.custom_size, self.custom_fps) = undo.custom;
            if undo.profile.0 != undo.profile.1 {
                self.profiles.choose(undo.profile.0);
                commands.push(Command::SaveProfiles);
            }
            commands.push(Command::SaveSettings);
        }
    }

    fn preset_button(&self) -> Size {
        if self.tv {
            Size {
                height: 72.0,
                ..Size::CONTROL
            }
        } else {
            Size::CONTROL
        }
    }
}

fn quiet_sized(ui: &mut Ui, words: &str, size: Size) -> Response {
    button_with(ui, None, None, words, None, Tone::Quiet, size)
}

fn paint_card(
    ui: &Ui,
    at: Rect,
    inset: f32,
    response: &Response,
    card: Card,
    on: bool,
    in_use: bool,
) {
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let mut shapes = Vec::new();
    let feel = glass::feel(ui.ctx(), response, 1.0, 1.0);
    let tone = if on { Tone::Selected } else { Tone::Quiet };
    tone.paint(&mut shapes, ui.ctx(), at, r);
    paint_lift(&mut shapes, ui.ctx(), at, r, feel.lift);
    if on {
        glass::rim(&mut shapes, ui.ctx(), at, r, 2.0, &|_| *ON_SURFACE);
    }
    let mut y = at.top() + inset;
    for (n, line) in card.lines.into_iter().enumerate() {
        let height = line.size().y;
        if n == 1 && in_use {
            // At the end of the short line, where no name needs the room.
            let x = at.right() - PAD.x - MARK / 2.0 + 4.0;
            let mark = Rect::from_center_size(Pos2::new(x, y + height / 2.0), Vec2::splat(MARK));
            shapes.extend(icons::shapes(Icon::Check, mark, *ON_SURFACE));
        }
        shapes.push(egui::Shape::galley(
            Pos2::new(at.left() + PAD.x, y),
            line,
            *ON_SURFACE,
        ));
        y += height + 2.0;
    }
    ui.painter().extend(shapes);
    focus_ring(
        ui,
        at,
        response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
}
