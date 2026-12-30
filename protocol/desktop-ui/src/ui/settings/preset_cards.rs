//! Presets, Android's one-tap sets of resolution, frame rate and bitrate, as cards that say what each
//! sets. A press on one shows every value it changes beside the present one, with Apply and Cancel;
//! afterwards Undo takes the stream settings back as they were, until one of them changes or the page is
//! left. The preset the settings match is marked, else the value reads Custom.

use super::*;

// The same keys identify the active preset and pin it to a PC, game or profile.
const TV_120_KEYS: &[&str] = &[
    "width",
    "height",
    "native_scale",
    "fps",
    "codec",
    "hdr",
    "sdr_10bit",
    "prefer_yuv444",
    "bitrate_kbps",
    "lower_bitrate",
    "adaptive_quality",
    "upscaling",
    "frame_pacing",
    "vsync",
    "vrr",
    "frame_generation",
    "frame_warp",
    "motion_cover",
];

fn apply_tv_120(s: &mut Settings, width: u32, height: u32) {
    (s.width, s.height, s.native_scale, s.fps) = (width, height, 100, 120);
    s.codec = crate::config::CodecPreference::Hevc;
    (s.hdr, s.sdr_10bit, s.prefer_yuv444) = (false, false, false);
    s.bitrate_kbps = 0;
    s.lower_bitrate = nightjar_policy::choices::LowerBitrate::Off;
    s.adaptive_quality = crate::config::QualityMode::Off;
    s.upscaling = crate::config::Upscaling::Bilinear;
    s.frame_pacing = FramePacing::Latency;
    (s.vsync, s.vrr) = (false, false);
    s.frame_generation = crate::config::FrameGeneration::Off;
    (s.frame_warp, s.motion_cover) = (false, false);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Choice {
    Standard(Preset),
    FullHd,
    QuadHd,
}

impl From<Preset> for Choice {
    fn from(preset: Preset) -> Self {
        Self::Standard(preset)
    }
}

impl Choice {
    const FAST: [Self; 2] = [Self::FullHd, Self::QuadHd];

    fn label(self) -> &'static str {
        match self {
            Self::Standard(p) => preset_label(p),
            Self::FullHd => "1080p at 120 fps",
            Self::QuadHd => "1440p at 120 fps",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Standard(p) => preset_key(p),
            Self::FullHd => "preset-1080p120",
            Self::QuadHd => "preset-1440p120",
        }
    }

    fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Standard(_) => &CHANGES,
            _ => TV_120_KEYS,
        }
    }

    fn apply(self, s: &mut Settings, hz: Option<f32>) {
        match self {
            Self::Standard(p) => apply_preset(s, p, hz),
            Self::FullHd => apply_tv_120(s, 1920, 1080),
            Self::QuadHd => apply_tv_120(s, 2560, 1440),
        }
    }
}

const FAST_LINES: [(&str, &str, bool); 10] = [
    ("codec", "Video codec", true),
    ("hdr", "HDR", true),
    ("sdr_10bit", "10-bit SDR", false),
    ("prefer_yuv444", "4:4:4 full color", false),
    ("lower_bitrate", "Lower bitrate", false),
    ("adaptive_quality", "Adaptive quality", false),
    ("frame_generation", "Frame generation", false),
    ("frame_warp", "Frame Warp", false),
    ("motion_cover", "Smooth over lost frames", false),
    ("upscaling", "Upscaling", true),
];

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

/// The cards' state between frames.
#[derive(Default)]
pub(in crate::ui) struct PresetCards {
    /// The preset whose values show beside the present ones.
    pub(in crate::ui) draft: Option<Choice>,
    undo: Option<Undo>,
    /// The comparison came or went, and what the focus and the page go to with it.
    land: Option<Land>,
    /// The frame the cards were last drawn in.
    drawn: u64,
    scope: Option<Screen>,
}

struct Undo {
    /// The values the preset replaced.
    before: Overrides,
    /// The stream settings as the preset left them.
    after: (u64, u64),
    custom: (Option<Screen>, Option<Screen>),
    preset: Choice,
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
        self.land = Some(Land::Card(preset));
        true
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
    preset: Choice,
    lines: Vec<std::sync::Arc<egui::Galley>>,
}

const PAD: Vec2 = vec2(14.0, 12.0);
const GAP: f32 = space::S;
/// The room of the mark on the card the settings match.
const MARK: f32 = 18.0;

impl Launcher {
    fn card_settings(&self) -> &Settings {
        if self.screen == Screen::Settings {
            &self.settings
        } else {
            &self.edit_settings
        }
    }

    fn offers_fast_cards(&self) -> bool {
        self.apple_tv && matches!(self.settings_view.section, "Video" | "Display & image")
    }

    fn preset_lines(&self, preset: Choice, vrr_capable: bool) -> Vec<Line> {
        let mut then = self.card_settings().clone();
        preset.apply(&mut then, self.display.reported_refresh_hz());
        let value = |key: &str, s: &Settings| {
            // None of these names a controller's button.
            let style = crate::glyphs::Style::Xbox;
            value_text_for(key, s, &self.display, style, self.tv)
        };
        LINES
            .into_iter()
            .filter(|&(key, ..)| match preset {
                Choice::Standard(_) => key != "vrr" || vrr_capable,
                _ => !matches!(key, "fractional_vsync" | "upscaling"),
            })
            .chain(
                FAST_LINES
                    .into_iter()
                    .filter(|_| !matches!(preset, Choice::Standard(_))),
            )
            .filter_map(|(key, name, always)| {
                let (now, then) = (value(key, self.card_settings()), value(key, &then));
                (always || now != then).then_some(Line { name, now, then })
            })
            .collect()
    }

    /// The cards, and under them the comparison or the way back.
    pub(super) fn presets_row(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let frame = ui.ctx().cumulative_frame_nr();
        let fast = self.offers_fast_cards();
        let cards = &mut self.settings_view.presets;
        cards.leave_before(frame.saturating_sub(1));
        if cards.scope != Some(self.screen) {
            *cards = PresetCards::default();
            cards.scope = Some(self.screen);
        }
        cards.drawn = frame;
        let settings = if self.screen == Screen::Settings {
            &self.settings
        } else {
            &self.edit_settings
        };
        if cards
            .undo
            .as_ref()
            .is_some_and(|u| u.after != settings.keys_digest(u.preset.keys()))
        {
            cards.undo = None;
        }
        let vrr_capable = self.vrr_capable();
        let hz = self.display.reported_refresh_hz();
        let chosen = Choice::FAST
            .into_iter()
            .find(|choice| {
                if !fast {
                    return false;
                }
                let mut target = settings.clone();
                choice.apply(&mut target, hz);
                settings.keys_digest(TV_120_KEYS) == target.keys_digest(TV_120_KEYS)
            })
            .or_else(|| {
                if self.screen != Screen::Settings {
                    return None;
                }
                presets::chosen(&preset_current(settings, vrr_capable, hz)).map(Choice::Standard)
            });
        let value = match chosen {
            Some(Choice::Standard(p)) => preset_value(p),
            Some(choice) => choice.label().to_owned(),
            None => tr("Custom").to_owned(),
        };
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
            ui.add_space(space::S);
            self.preset_grid(ui, chosen);
            ui.add_space(space::S);
            if let Some(preset) = self.settings_view.presets.draft {
                self.preset_comparison(ui, preset, vrr_capable, commands);
            } else if self.settings_view.presets.undo.is_some() {
                self.preset_undo(ui, commands);
            }
            if self.screen == Screen::Settings {
                ui.label(
                RichText::new(tr("Native suits games. Desktop text suits reading and work; for sharper colored text, also turn on 4:4:4 full color where available."))
                    .font(regular(text::CAPTION))
                    .color(ON_SURFACE_VARIANT),
            );
            }
        });
    }

    fn preset_grid(&mut self, ui: &mut Ui, chosen: Option<Choice>) {
        let draft = self.settings_view.presets.draft;
        let width = ui.available_width();
        let per_line = match width {
            w if w >= 520.0 => 3,
            w if w >= 280.0 => 2,
            _ => 1,
        };
        let each = (width - GAP * (per_line - 1) as f32) / per_line as f32;
        let room = each - 2.0 * PAD.x;
        // An Apple TV runs on mains power: nothing for Battery saver to save.
        let offered = Preset::ALL
            .into_iter()
            .filter(|p| {
                self.screen == Screen::Settings && !(self.apple_tv && *p == Preset::BatterySaver)
            })
            .map(Choice::Standard)
            .chain(
                Choice::FAST
                    .into_iter()
                    .filter(|_| self.offers_fast_cards()),
            );
        // One size for all the names: the smaller one where a name would need a second line.
        let fits = |preset: Choice| {
            ui.painter()
                .layout_no_wrap(
                    tr(preset.label()).to_owned(),
                    semibold(text::CONTROL),
                    Color32::PLACEHOLDER,
                )
                .size()
                .x
                <= room
        };
        let name_font = semibold(if offered.clone().all(fits) {
            text::CONTROL
        } else {
            text::LABEL
        });
        let cards: Vec<Card> = offered
            .map(|preset| {
                let mut s = self.card_settings().clone();
                preset.apply(&mut s, self.display.reported_refresh_hz());
                let (w, h, fps, _) = stream_mode(&s, self.display);
                let picture = format!("{w} × {h} · {}", trf("{} fps", &[&fps]));
                let pacing = tr(s.frame_pacing.label());
                let line = |words: &str, font, ink, room| {
                    ui.painter().layout(words.to_owned(), font, ink, room)
                };
                let quiet = *ON_SURFACE_VARIANT;
                let lines = vec![
                    line(tr(preset.label()), name_font.clone(), *ON_SURFACE, room),
                    line(&picture, regular(text::CAPTION), quiet, room - MARK - 4.0),
                    line(pacing, regular(text::CAPTION), quiet, room),
                ];
                Card { preset, lines }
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
            let preset = card.preset;
            let said = format!("{}, {}", card.lines[1].text(), card.lines[2].text());
            let current =
                draft.unwrap_or(preset) == preset && (draft.is_some() || chosen == Some(preset));
            let response = ui
                .interact(at, Id::unique(preset.key()), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                let name = tr(preset.label());
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, current, name)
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
                chosen == Some(preset),
            );
            self.focus_item(&response, preset.key(), false);
            let view = &mut self.settings_view.presets;
            if view.land == Some(Land::Card(preset)) {
                view.land = None;
                response.request_focus();
            }
            if response.clicked() {
                // The one in use changes nothing. Undo stays for when this is closed again.
                view.draft = (chosen != Some(preset)).then_some(preset);
                let focus = keys && response.has_focus() && !ui.input(|i| i.pointer.any_released());
                view.land = view.draft.map(|_| Land::Apply { focus });
            }
        }
    }

    /// Every value `preset` sets beside the present one.
    fn preset_comparison(
        &mut self,
        ui: &mut Ui,
        preset: Choice,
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
        let names = laid.iter().map(|l| l.0.size().x).fold(0.0, f32::max) + space::L;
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
        ui.add_space(space::M);
        let size = self.preset_button();
        let (mut apply, mut cancel) = (None, None);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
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
        ui.add_space(space::M);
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
            let mut before = Overrides::default();
            let layered = self.screen != Screen::Settings;
            if layered {
                before = self.edit_overrides.clone();
            } else {
                before.capture(&self.settings, preset.keys());
            }
            let custom = (self.custom_size.take(), self.custom_fps.take());
            let hz = self.display.reported_refresh_hz();
            if layered {
                preset.apply(&mut self.edit_settings, hz);
                self.edit_overrides
                    .capture(&self.edit_settings, preset.keys());
            } else {
                preset.apply(&mut self.settings, hz);
            }
            let after = self.card_settings().keys_digest(preset.keys());
            let view = &mut self.settings_view.presets;
            view.draft = None;
            view.undo = Some(Undo {
                before,
                after,
                custom,
                preset,
            });
            view.land = apply.has_focus().then_some(Land::Undo);
            commands.extend(self.screen.save_command());
        }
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
            ui.add_space(space::S);
            button = Some(quiet_sized(ui, tr("Undo"), size));
        });
        ui.add_space(space::M);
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
            view.land = button.has_focus().then_some(Land::Card(undo.preset));
            if self.screen == Screen::Settings {
                self.settings = undo.before.apply(&self.settings);
            } else {
                for key in undo.preset.keys() {
                    self.edit_overrides
                        .set(key, undo.before.value(key).cloned());
                }
                self.edit_settings = self.edit_overrides.apply(&self.inherited_settings);
            }
            (self.custom_size, self.custom_fps) = undo.custom;
            commands.extend(self.screen.save_command());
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
    let r = f32::from(radius::CONTROL);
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
    focus_ring(ui, at, response, radius::CONTROL);
}
