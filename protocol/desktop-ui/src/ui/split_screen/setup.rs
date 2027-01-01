//! Split screen's setup page. Every row is one target as wide as its group, with its value at the
//! end: A opens a row's choices over the page, flips a switch, and left and right move a slider. The
//! two sides stand next to each other as they will on the screen, so a controller goes between them
//! with left and right and reaches everything, Start split screen last, with up and down.

use super::*;
use crate::stream_overlay_widgets::{kbps_for, position_for, positions_for, slider_ceiling};
use crate::ui::dialogs::{ChoiceSearch, SheetChoice, choice_sheet};

/// A row whose choices open in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::ui) enum Pick {
    Layout,
    Resolution,
    Host(Side),
    Game(Side),
    Profile(Side),
    Output(Side),
    Microphone(Side),
}

/// The page's rows, in the order a controller meets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    Pick(Pick),
    Automatic,
    Bitrate,
    Share,
    Start,
}

impl Item {
    fn id(self) -> Id {
        Id::unique(("split-setup", self))
    }

    fn key(self) -> String {
        format!("split-{self:?}")
    }

    /// Left and right are the slider's own.
    fn slides(self) -> bool {
        matches!(self, Self::Bitrate | Self::Share)
    }
}

/// A side's rows, top to bottom.
const fn side_rows(side: Side) -> [Item; 5] {
    [
        Item::Pick(Pick::Host(side)),
        Item::Pick(Pick::Game(side)),
        Item::Pick(Pick::Profile(side)),
        Item::Pick(Pick::Output(side)),
        Item::Pick(Pick::Microphone(side)),
    ]
}

const ROW_H: f32 = 48.0;
/// A slider under its words, where a row has no room for both beside each other.
const SLIDER_ROW_H: f32 = 76.0;
const ROW_PAD: f32 = 16.0;
/// The page's groups are no wider than this: a value stays near its name on a wide window.
const WIDEST: f32 = 1760.0;
/// From this width on the sides stand next to each other.
const TWO_COLUMNS: f32 = 720.0;
/// From this width on a slider stands beside its words.
const SLIDER_BESIDE: f32 = 620.0;
/// How wide a list of choices opens at the most, under its row's value.
const LIST_W: f32 = 420.0;

/// What a row shows at its end.
enum End {
    /// The choice made, and whether there is one yet.
    Choice(String, bool),
    Switch(bool),
    /// A slider draws the rest itself, left of its words.
    Words(String),
    /// A number to type stands there, this wide.
    Field(f32),
}

/// Where Down, Up, Left or Right goes from a row; None leaves it to egui (Up from the first row, to
/// the top bar). `column`: the side last visited, where the way back up from Start leads.
fn step(screen: &[Item], two_columns: bool, from: Item, key: Key, column: Side) -> Option<Item> {
    let sides = Side::BOTH.map(side_rows);
    let place = |side: Side| sides[side.index()].iter().position(|i| *i == from);
    let at = Side::BOTH
        .into_iter()
        .find_map(|s| place(s).map(|i| (s, i)));
    let last = |side: Side| sides[side.index()][4];
    match (key, at) {
        (Key::ArrowDown, Some((side, i))) => Some(match sides[side.index()].get(i + 1) {
            Some(next) => *next,
            None if two_columns || side == Side::Second => Item::Start,
            None => sides[1][0],
        }),
        (Key::ArrowUp, Some((side, i))) => match i.checked_sub(1) {
            Some(above) => Some(sides[side.index()][above]),
            None if two_columns || side == Side::First => screen.last().copied(),
            None => Some(last(Side::First)),
        },
        (Key::ArrowLeft, Some((Side::Second, i))) if two_columns => Some(sides[0][i]),
        (Key::ArrowRight, Some((Side::First, i))) if two_columns => Some(sides[1][i]),
        (Key::ArrowUp, None) if from == Item::Start => {
            Some(last(if two_columns { column } else { Side::Second }))
        }
        (Key::ArrowDown, None) if from == Item::Start => Some(from),
        (Key::ArrowDown | Key::ArrowUp, None) => {
            let i = screen.iter().position(|i| *i == from)?;
            if key == Key::ArrowUp {
                return screen.get(i.checked_sub(1)?).copied();
            }
            Some(screen.get(i + 1).copied().unwrap_or(if two_columns {
                sides[column.index()][0]
            } else {
                sides[0][0]
            }))
        }
        // Nothing that way: the focus stays, rather than go to whatever the page has farthest there.
        _ => Some(from),
    }
}

/// The words of a sound device: the system's default, or its name.
pub(super) fn device_label(name: &str) -> String {
    if name.is_empty() {
        tr("System default").to_owned()
    } else {
        name.to_owned()
    }
}

impl SplitDraft {
    /// The first choice still to make before split screen can start.
    fn missing(&self) -> Option<Pick> {
        Side::BOTH.into_iter().find_map(|side| {
            let d = &self.sides[side.index()];
            if d.host.is_none() {
                Some(Pick::Host(side))
            } else if d.app.is_none() {
                Some(Pick::Game(side))
            } else {
                None
            }
        })
    }

    /// A PC picked for a side. The other side's PC trades places with this side's, its game and
    /// profile with it: a PC plays on one side only, and there may be no third one to pick.
    fn pick_host(&mut self, side: Side, host: u64) {
        let [first, second] = &mut self.sides;
        let (here, there) = match side {
            Side::First => (first, second),
            Side::Second => (second, first),
        };
        if there.host == Some(host) {
            std::mem::swap(&mut here.host, &mut there.host);
            std::mem::swap(&mut here.app, &mut there.app);
            std::mem::swap(&mut here.profile, &mut there.profile);
        } else if here.host != Some(host) {
            here.host = Some(host);
            here.app = None;
        }
    }
}

impl Launcher {
    /// The split screen setup page.
    pub(in crate::ui) fn split_page(
        &mut self,
        ui: &mut Ui,
        view: &View,
        commands: &mut Vec<Command>,
    ) {
        let paired: Vec<&Host> = view
            .hosts
            .list
            .iter()
            .filter(|h| h.paired() && self.in_library(h))
            .collect();
        let ids: Vec<u64> = paired.iter().map(|h| h.id).collect();
        self.split_draft.fill_hosts(&ids);
        ui.label(
            RichText::new(tr(
                "Two games from two PCs on one screen. Each side streams half of the resolution chosen here and a share of the bitrate.",
            ))
            .font(regular(text::BODY))
            .color(ON_SURFACE_VARIANT),
        );
        if paired.len() < 2 {
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            ui.label(
                RichText::new(tr(
                    "Split screen needs two paired PCs. Pair another PC first.",
                ))
                .font(semibold(text::BODY))
                .color(ON_SURFACE),
            );
            return;
        }
        for d in &mut self.split_draft.sides {
            let Some(host) = d.host.and_then(|id| paired.iter().find(|h| h.id == id)) else {
                continue;
            };
            match &host.apps {
                Apps::NotLoaded => commands.push(Command::LoadApps(host.id)),
                // A game that is no longer there is none.
                Apps::Loaded(apps) if d.app.is_some_and(|id| !apps.iter().any(|a| a.id == id)) => {
                    d.app = None;
                }
                _ => {}
            }
        }
        // Each side streams with its profile's settings, or the ones a stream would use now.
        let bases = Side::BOTH.map(|side| {
            let profile = self.split_draft.sides[side.index()].profile;
            match profile.and_then(|id| self.profiles.entries.iter().find(|p| p.id == id)) {
                Some(p) => p.settings.apply(&self.settings),
                None => self.settings.clone(),
            }
        });
        let width = ui.available_width().min(WIDEST);
        let two_columns = width >= TWO_COLUMNS;
        let missing = self.split_draft.missing();
        // A setup from last time starts with one press; else the page waits on what is missing.
        let first = missing.map_or(Item::Start, Item::Pick);
        let mut page = Page {
            first,
            open: None,
            rows: Vec::new(),
        };

        let mut screen = vec![
            Item::Pick(Pick::Layout),
            Item::Pick(Pick::Resolution),
            Item::Automatic,
        ];
        if self.split_draft.bitrate_kbps != 0 {
            screen.push(Item::Bitrate);
        }
        screen.push(Item::Share);
        section(ui, "Screen");
        self.split_group(ui, width, &screen, &paired, &bases, &mut page);
        let layout = self.split_draft.layout;
        if two_columns {
            let gap = crate::theme::plugin_metrics::gap(space::L);
            let column = (width - gap) / 2.0;
            let top = ui.cursor().min;
            for side in Side::BOTH {
                let left = top.x + side.index() as f32 * (column + gap);
                let area = Rect::from_min_size(pos2(left, top.y), vec2(column, 0.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                    section(ui, side_label(side, layout));
                    self.split_group(ui, column, &side_rows(side), &paired, &bases, &mut page);
                });
            }
        } else {
            for side in Side::BOTH {
                section(ui, side_label(side, layout));
                self.split_group(ui, width, &side_rows(side), &paired, &bases, &mut page);
            }
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::L));
        self.split_start(ui, width, missing, &mut page, commands);

        if let Some(pick) = self.split_pick_closed.take() {
            ui.memory_mut(|m| {
                m.request_focus(Item::Pick(pick).id());
                m.move_focus(egui::FocusDirection::None);
            });
        }
        if let Some(pick) = self.split_pick {
            self.split_choices(ui, pick, &paired, &page, commands);
        } else {
            self.split_walk(ui, &screen, two_columns);
        }
        if let Some(pick) = page.open {
            // From the next frame on: the press that opened the list is not a choice in it.
            self.split_pick = Some(pick);
            self.split_pick_opened = true;
            self.split_query.clear();
            ui.ctx().request_repaint();
        }
    }

    /// Moves the focus from row to row with the arrow keys and the D-pad: egui's own search goes by
    /// distance, and between a row across the page and two half as wide under it that is a guess.
    fn split_walk(&mut self, ui: &Ui, screen: &[Item], two_columns: bool) {
        if numpad::is_open(ui.ctx()) {
            return;
        }
        // The bitrate's field belongs to its row.
        let focused = ui
            .memory(|m| m.focused())
            .map(|id| match self.split_field == Some(id) {
                true => Item::Bitrate.id(),
                false => id,
            });
        let items = screen
            .iter()
            .copied()
            .chain(Side::BOTH.into_iter().flat_map(side_rows))
            .chain([Item::Start]);
        let Some(from) = items.clone().find(|i| Some(i.id()) == focused) else {
            return;
        };
        if let Some(side) = Side::BOTH
            .into_iter()
            .find(|s| side_rows(*s).contains(&from))
        {
            self.split_column = side;
        }
        for key in [
            Key::ArrowDown,
            Key::ArrowUp,
            Key::ArrowLeft,
            Key::ArrowRight,
        ] {
            if from.slides() && matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                continue;
            }
            let Some(to) = step(screen, two_columns, from, key, self.split_column) else {
                continue;
            };
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                ui.memory_mut(|m| {
                    m.request_focus(to.id());
                    m.move_focus(egui::FocusDirection::None);
                });
                ui.ctx().request_repaint();
                return;
            }
        }
    }

    /// One group of rows, as wide as `width`.
    fn split_group(
        &mut self,
        ui: &mut Ui,
        width: f32,
        items: &[Item],
        paired: &[&Host],
        bases: &[Settings; 2],
        page: &mut Page,
    ) {
        let beside = width >= SLIDER_BESIDE;
        let height = |item: &Item| match item.slides() && !beside {
            true => SLIDER_ROW_H,
            false => ROW_H,
        };
        let total = items.iter().map(height).sum();
        let (group, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
        let mut shapes = Vec::new();
        glass::group(
            &mut shapes,
            ui.ctx(),
            group,
            crate::theme::plugin_metrics::surface(design_tokens::RADIUS_GROUP),
            group_fill(),
        );
        ui.painter().extend(shapes);
        let mut top = group.top();
        for (n, item) in items.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(group.left(), top), vec2(width, height(item)));
            top = rect.bottom();
            if n > 0 {
                ui.painter().hline(
                    rect.left() + ROW_PAD..=rect.right(),
                    rect.top(),
                    Stroke::new(1.0, crate::theme::shade::TINT_SEPARATOR.get()),
                );
            }
            self.split_row(ui, rect, *item, beside, paired, bases, page);
        }
    }

    #[allow(clippy::too_many_arguments)] // a row, where it stands, and what its value is read from
    fn split_row(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        item: Item,
        beside: bool,
        paired: &[&Host],
        bases: &[Settings; 2],
        page: &mut Page,
    ) {
        let display = self.display;
        let (label, hint, end) = self.split_words(item, paired);
        page.rows.push((item, rect));
        let response = match item {
            Item::Bitrate | Item::Share => {
                let response = self.split_slider(ui, rect, item, beside, bases);
                name_for_readers(ui, &response, label, hint);
                response
            }
            _ => {
                let response = ui.interact(rect, item.id(), Sense::click());
                let said = match &end {
                    End::Choice(value, _) | End::Words(value) => value.clone(),
                    End::Switch(_) | End::Field(_) => String::new(),
                };
                response.widget_info(|| match end {
                    End::Switch(on) => {
                        egui::WidgetInfo::selected(egui::Role::Switch, true, on, tr(label))
                    }
                    _ => egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        true,
                        format!("{}, {said}", tr(label)),
                    ),
                });
                name_for_readers(ui, &response, label, hint);
                response
            }
        };
        paint_row(ui, rect, &response, tr(label), tr(hint), &end, item, beside);
        self.focus_item(&response, &item.key(), item == page.first);
        if item == Item::Bitrate {
            self.split_bitrate_field(ui, rect, beside, bases, &response);
        }
        if !response.clicked() || item.slides() {
            return;
        }
        use nightjar_policy::ui_feedback_contract::Event as Feedback;
        match item {
            Item::Automatic => {
                feedback_hook::report(ui.ctx(), Feedback::Toggle);
                let draft = &mut self.split_draft;
                draft.bitrate_kbps = match draft.bitrate_kbps {
                    0 => whole_screen_kbps(bases, draft, display),
                    _ => 0,
                };
            }
            Item::Pick(pick) => {
                feedback_hook::report(ui.ctx(), Feedback::Confirm);
                page.open = Some(pick);
            }
            _ => {}
        }
    }

    /// A row's name, what it is for, and its value.
    fn split_words(&self, item: Item, paired: &[&Host]) -> (&'static str, &'static str, End) {
        let draft = &self.split_draft;
        let side = |s: Side| &draft.sides[s.index()];
        let host = |s: Side| {
            side(s)
                .host
                .and_then(|id| paired.iter().find(|h| h.id == id))
        };
        match item {
            Item::Pick(Pick::Layout) => (
                en("Layout"),
                en("Side by side cuts the screen down the middle; top and bottom cuts it across."),
                End::Choice(tr(layout_label(draft.layout)).to_owned(), true),
            ),
            Item::Pick(Pick::Resolution) => (
                en("Resolution"),
                en("The whole screen's: each side streams half of it."),
                End::Choice(resolution_label(draft.resolution, self.display), true),
            ),
            Item::Automatic => (
                en("Automatic bitrate"),
                en(
                    "The whole screen's, shared by both sides. Automatic gives what a stream of the whole screen would start at.",
                ),
                End::Switch(draft.bitrate_kbps == 0),
            ),
            Item::Bitrate => (
                en("Bitrate"),
                en(
                    "Video bandwidth per second. Higher looks sharper; lower it if the stream stutters or drops frames.",
                ),
                End::Field(FIELD_W),
            ),
            Item::Share => (
                en("Bitrate share"),
                en("How the bitrate is shared between the sides. It can change during the stream."),
                End::Words(share_line(draft.layout, draft.share)),
            ),
            Item::Pick(Pick::Host(s)) => (
                en("PC"),
                en("The PC this side streams from."),
                match host(s) {
                    Some(h) => End::Choice(h.display_name().to_owned(), true),
                    None => End::Choice(tr("Pick a PC").to_owned(), false),
                },
            ),
            Item::Pick(Pick::Game(s)) => (
                en("Game"),
                en("The game this side plays, resumed if it already runs."),
                match host(s).map(|h| &h.apps) {
                    Some(Apps::Loaded(apps)) => side(s)
                        .app
                        .and_then(|id| apps.iter().find(|a| a.id == id))
                        .map_or_else(
                            || End::Choice(tr("Pick a game").to_owned(), false),
                            |a| End::Choice(a.name.clone(), true),
                        ),
                    Some(Apps::Failed(why)) => {
                        End::Choice(trf("The PC's games could not be read: {}", &[why]), false)
                    }
                    Some(_) => End::Choice(tr("Reading the PC's games…").to_owned(), true),
                    None => End::Choice(tr("Pick a game").to_owned(), false),
                },
            ),
            Item::Pick(Pick::Profile(s)) => (
                en("PC profile"),
                en(
                    "This PC's settings, its frame rate too, for everything but the resolution and bitrate.",
                ),
                End::Choice(
                    side(s)
                        .profile
                        .and_then(|id| self.profiles.entries.iter().find(|p| p.id == id))
                        .map_or_else(|| tr("Profile in use").to_owned(), |p| p.name.clone()),
                    true,
                ),
            ),
            Item::Pick(Pick::Output(s)) => (
                en("Sound output"),
                en("Where this side's sound plays."),
                End::Choice(device_label(&side(s).audio_output), true),
            ),
            Item::Pick(Pick::Microphone(s)) => (
                en("Microphone"),
                en("Which microphone this side's PC hears."),
                End::Choice(device_label(&side(s).microphone), true),
            ),
            Item::Start => (en("Start split screen"), "", End::Words(String::new())),
        }
    }

    /// The rail of a slider's row, which is the row's one control.
    fn split_slider(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        item: Item,
        beside: bool,
        bases: &[Settings; 2],
    ) -> Response {
        // Both bars end at the same place, before the bitrate's field and the share's words.
        let share = share_line(self.split_draft.layout, self.split_draft.share);
        let words = measure_value(ui, &share).max(FIELD_W);
        let right = rect.right()
            - ROW_PAD
            - if beside {
                words + crate::theme::plugin_metrics::gap(space::M)
            } else {
                0.0
            };
        let room = if beside {
            (rect.width() * 0.4).min(right - rect.left() - ROW_PAD - 180.0)
        } else {
            rect.width() - 2.0 * ROW_PAD
        };
        let (top, height) = if beside {
            (rect.top(), rect.height())
        } else {
            (rect.top() + 34.0, rect.height() - 40.0)
        };
        let area = Rect::from_min_size(pos2(right - room, top), vec2(room, height));
        let draft = &mut self.split_draft;
        ui.scope_builder(
            egui::UiBuilder::new()
                .scope_id(item.id().with("rail"))
                .max_rect(area)
                .layout(egui::Layout::left_to_right(Align::Center)),
            |ui| match item {
                Item::Bitrate => {
                    let ceiling = bitrate_ceiling(ui, bases, draft);
                    // The steps of the Control Center's bitrate bar: fine at the bottom, wide at the top.
                    let before = position_for(draft.bitrate_kbps, ceiling).round();
                    let mut at = before;
                    let r = crate::theme::bare_slider(
                        ui,
                        item.id(),
                        &mut at,
                        0.0..=f64::from(positions_for(ceiling)),
                        1.0,
                        room,
                        false,
                    );
                    if at != before {
                        draft.bitrate_kbps = kbps_for(at, ceiling);
                    }
                    r
                }
                _ => crate::theme::bare_slider(
                    ui,
                    item.id(),
                    &mut draft.share,
                    SHARE_MIN..=SHARE_MAX,
                    f64::from(SHARE_STEP),
                    room,
                    false,
                ),
            },
        )
        .inner
    }

    /// The bitrate as a number, at the end of its row: clicked it takes typing. From the row, A opens
    /// the number pad and Enter goes into the field, as Settings' sliders do.
    fn split_bitrate_field(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        beside: bool,
        bases: &[Settings; 2],
        row: &Response,
    ) {
        let middle = if beside {
            rect.center().y
        } else {
            rect.top() + 20.0
        };
        let size = vec2(FIELD_W, 32.0);
        let area = Rect::from_min_size(
            pos2(rect.right() - ROW_PAD - size.x, middle - size.y / 2.0),
            size,
        );
        let ceiling = f64::from(bitrate_ceiling(ui, bases, &self.split_draft)) / 1000.0;
        let kbps = &mut self.split_draft.bitrate_kbps;
        let mut mbps = f64::from(*kbps) / 1000.0;
        // Up and Down leave it for the rows over and under it, as they leave the bar.
        if self.split_field.is_some() && self.split_field == ui.memory(|m| m.focused()) {
            for (key, to) in [
                (Key::ArrowUp, Item::Automatic),
                (Key::ArrowDown, Item::Share),
            ] {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                    ui.memory_mut(|m| {
                        m.request_focus(to.id());
                        m.move_focus(egui::FocusDirection::None);
                    });
                }
            }
        }
        // Before the field is drawn: it selects its number as the focus arrives, so typing replaces it.
        if let Some(id) = self.split_field
            && std::mem::take(&mut self.split_types)
        {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let field = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .scope_id(row.id.with("field"))
                    .max_rect(area)
                    .layout(egui::Layout::right_to_left(Align::Center)),
                |ui| {
                    step_value(ui, &mut mbps, 0.5..=ceiling, 1.0, |field| {
                        field.suffix(" Mbps").max_decimals(1).speed(0.5)
                    })
                },
            )
            .inner;
        slider_field(ui, row.id, field.id);
        if field.changed() {
            *kbps = (mbps * 1000.0).round() as u32;
        }
        let ctx = ui.ctx();
        if let Some(typed) = numpad::take_committed(ctx, row.id) {
            *kbps = (typed.clamp(0.5, ceiling) * 1000.0).round() as u32;
        }
        self.split_field = Some(field.id);
        let asked = row.has_focus()
            && !numpad::is_open(ctx)
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, Key::Enter)
                    || i.consume_key(egui::Modifiers::NONE, Key::F2)
            });
        if asked && numpad::pad_active(ctx) {
            numpad::open(ctx, row.id, mbps, 0.5, ceiling, 1.0, true);
        } else if asked {
            self.split_types = true;
            ctx.request_repaint();
        }
    }

    /// Start split screen, or what is still to choose: pressed too early it goes there.
    fn split_start(
        &mut self,
        ui: &mut Ui,
        width: f32,
        missing: Option<Pick>,
        page: &mut Page,
        commands: &mut Vec<Command>,
    ) {
        let ready = self.split_draft.setup();
        let line = vec2(width, design_tokens::LAYOUT_TOUCH_MIN);
        let end = egui::Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(line, end, |ui| {
            let tone = if ready.is_ok() {
                Tone::Primary
            } else {
                Tone::Quiet
            };
            let start = widgets::button_with(
                ui,
                Some(Item::Start.id()),
                Some(Icon::Play),
                tr("Start split screen"),
                None,
                tone,
                Size {
                    height: design_tokens::LAYOUT_TOUCH_MIN,
                    pad: 22.0,
                    font: text::BODY,
                },
            );
            page.rows.push((Item::Start, start.rect));
            self.focus_item(&start, &Item::Start.key(), page.first == Item::Start);
            match (&ready, missing) {
                (Ok(setup), _) if start.clicked() => {
                    commands.push(Command::StartSplit(Box::new(setup.clone())));
                }
                (Err(_), Some(pick)) if start.clicked() => {
                    ui.memory_mut(|m| m.request_focus(Item::Pick(pick).id()));
                    ui.ctx().request_repaint();
                }
                _ => {}
            }
            if let Err(why) = &ready {
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.label(
                    RichText::new(tr(why))
                        .font(regular(text::LABEL))
                        .color(ON_SURFACE_VARIANT),
                );
            }
        });
    }

    /// The open row's choices, over the page.
    fn split_choices(
        &mut self,
        ui: &Ui,
        pick: Pick,
        paired: &[&Host],
        page: &Page,
        commands: &mut Vec<Command>,
    ) {
        let Some(row) = page.rows.iter().find(|(i, _)| *i == Item::Pick(pick)) else {
            self.split_pick = None;
            return;
        };
        let anchor = Rect::from_min_max(
            pos2((row.1.right() - LIST_W).max(row.1.left()), row.1.top()),
            row.1.max,
        );
        // A line's words, its icon, and whether it is the one chosen.
        let item = |label: String, icon: Option<Icon>, here: bool| (label, icon, here);
        // Each choice with what it sets.
        let mut choices: Vec<(SheetChoice, Choice)> = Vec::new();
        let draft = &self.split_draft;
        match pick {
            Pick::Layout => {
                for layout in [Layout::SideBySide, Layout::TopBottom] {
                    let label = tr(layout_label(layout)).to_owned();
                    let here = draft.layout == layout;
                    choices.push((item(label, None, here), Choice::Layout(layout)));
                }
            }
            Pick::Resolution => {
                for size in std::iter::once(None).chain(RESOLUTIONS.map(Some)) {
                    let label = resolution_label(size, self.display);
                    let here = draft.resolution == size;
                    choices.push((item(label, None, here), Choice::Resolution(size)));
                }
            }
            Pick::Host(side) => {
                for host in paired {
                    let here = draft.sides[side.index()].host == Some(host.id);
                    choices.push((
                        item(host.display_name().to_owned(), Some(Icon::Monitor), here),
                        Choice::Host(side, host.id),
                    ));
                }
            }
            Pick::Game(side) => {
                let d = &draft.sides[side.index()];
                let host = d.host.and_then(|id| paired.iter().find(|h| h.id == id));
                match host.map(|h| (&h.apps, h.id)) {
                    Some((Apps::Loaded(apps), _)) => {
                        for app in apps.iter().filter(|a| !a.is_control_action()) {
                            choices.push((
                                item(app.name.clone(), None, d.app == Some(app.id)),
                                Choice::Game(side, app.id),
                            ));
                        }
                    }
                    // Nothing to choose from: a press reads the list once more.
                    Some((Apps::Failed(_), host)) => commands.push(Command::LoadApps(host)),
                    _ => {}
                }
            }
            Pick::Profile(side) => {
                let now = draft.sides[side.index()].profile;
                let label = tr("Profile in use").to_owned();
                choices.push((
                    item(label, None, now.is_none()),
                    Choice::Profile(side, None),
                ));
                for p in &self.profiles.entries {
                    choices.push((
                        item(p.name.clone(), None, now == Some(p.id)),
                        Choice::Profile(side, Some(p.id)),
                    ));
                }
            }
            Pick::Output(side) | Pick::Microphone(side) => {
                let d = &draft.sides[side.index()];
                let hooks = crate::platform_hooks::hooks();
                let (now, devices) = match pick {
                    Pick::Output(_) => (&d.audio_output, (hooks.audio_playback_devices)()),
                    _ => (&d.microphone, (hooks.audio_recording_devices)()),
                };
                let mut add = |name: &str, label: String| {
                    choices.push((
                        item(label, None, now == name),
                        Choice::Device(pick, name.to_owned()),
                    ));
                };
                add("", device_label(""));
                // A device stays chosen while it is unplugged.
                if !now.is_empty() && !devices.iter().any(|name| name == now) {
                    add(now, trf("{} (disconnected)", &[now]));
                }
                for name in &devices {
                    add(name, name.clone());
                }
            }
        }
        if choices.is_empty() {
            self.split_pick = None;
            return;
        }
        let lines: Vec<_> = choices.iter().map(|(line, _)| line.clone()).collect();
        let opened = std::mem::take(&mut self.split_pick_opened);
        let long = matches!(pick, Pick::Game(_)) && lines.len() >= policy::SEARCH_FROM;
        let search = long.then_some(ChoiceSearch {
            words: &mut self.split_query,
            first: self.input_source == crate::input_source::InputSource::Keyboard,
        });
        let outcome = choice_sheet(
            ui.ctx(),
            Anchor::Below(anchor),
            Some(anchor.width()),
            &lines,
            opened,
            search,
        );
        if outcome == MenuOutcome::Open {
            return;
        }
        if let MenuOutcome::Chosen(n) = outcome
            && let Some((_, choice)) = choices.into_iter().nth(n)
        {
            self.split_draft.choose(choice);
        }
        self.split_pick = None;
        // Back on the row the list belongs to with the next frame: the list has the keyboard in this.
        self.split_pick_closed = Some(pick);
        ui.ctx().request_repaint();
    }
}

/// What a line of an open list sets.
enum Choice {
    Layout(Layout),
    Resolution(Option<(u32, u32)>),
    Host(Side, u64),
    Game(Side, i32),
    Profile(Side, Option<u64>),
    Device(Pick, String),
}

impl SplitDraft {
    fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Layout(layout) => self.layout = layout,
            Choice::Resolution(size) => self.resolution = size,
            Choice::Host(side, host) => self.pick_host(side, host),
            Choice::Game(side, app) => self.sides[side.index()].app = Some(app),
            Choice::Profile(side, profile) => self.sides[side.index()].profile = profile,
            Choice::Device(Pick::Output(side), name) => {
                self.sides[side.index()].audio_output = name;
            }
            Choice::Device(Pick::Microphone(side), name) => {
                self.sides[side.index()].microphone = name;
            }
            Choice::Device(..) => {}
        }
    }
}

/// One frame of the page: what it drew where, and what a press asked for.
struct Page {
    /// Where the focus starts.
    first: Item,
    /// A row pressed this frame: its list opens with the next.
    open: Option<Pick>,
    rows: Vec<(Item, Rect)>,
}

fn resolution_label(size: Option<(u32, u32)>, screen: Display) -> String {
    match size {
        None => trf("Screen's own ({} × {})", &[&screen.width, &screen.height]),
        Some((w, h)) => format!("{w} × {h}"),
    }
}

/// The bitrate the bar and its field end at, for the sides' codecs.
fn bitrate_ceiling(ui: &Ui, bases: &[Settings; 2], draft: &SplitDraft) -> u32 {
    let pyrowave = bases.iter().any(|s| s.codec.is_pyrowave());
    let most = nightjar_policy::bitrate::max_bitrate_kbps(pyrowave);
    slider_ceiling(ui.ctx(), most, draft.bitrate_kbps)
}

/// What the bitrate's field takes at the end of its row.
const FIELD_W: f32 = 112.0;

fn measure_value(ui: &Ui, words: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(words.to_owned(), regular(text::BODY), *ON_SURFACE)
        .size()
        .x
}

/// Paints a row: its name, under it what it is for while the row is in hand, its value at the end.
#[allow(clippy::too_many_arguments)] // a row's words and how it stands
fn paint_row(
    ui: &Ui,
    rect: Rect,
    response: &Response,
    label: &str,
    hint: &str,
    end: &End,
    item: Item,
    beside: bool,
) {
    let ctx = ui.ctx();
    let inner = rect.shrink2(vec2(4.0, 3.0));
    let round = crate::theme::plugin_metrics::control(design_tokens::RADIUS_CONTROL);
    let feel = glass::feel(ctx, response, 1.0, 1.0);
    let mut out = Vec::new();
    widgets::paint_lift(&mut out, ctx, inner, round, feel.lift);
    if let Some(bounds) = focus_bounds(ctx, inner, response) {
        glass::focus(&mut out, ctx, bounds, round, false);
    }
    ui.painter().extend(out);

    let middle = if item.slides() && !beside {
        rect.top() + 20.0
    } else {
        rect.center().y
    };
    let one_line = |words: &str, font: egui::FontId, ink: Color32, width: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
        ui.painter().layout_job(job)
    };
    let mut right = rect.right() - ROW_PAD;
    match end {
        End::Switch(on) => {
            let size = vec2(design_tokens::SIZE_SWITCH_W, design_tokens::SIZE_SWITCH_H);
            let track = Rect::from_min_size(pos2(right - size.x, middle - size.y / 2.0), size);
            let mut shapes = Vec::new();
            let along = widgets::switch_along(ctx, response.id, *on);
            widgets::switch_shapes(&mut shapes, ctx, track, along);
            ui.painter().extend(shapes);
            right = track.left() - crate::theme::plugin_metrics::gap(space::M);
        }
        End::Choice(value, chosen) => {
            let icon = Rect::from_center_size(pos2(right - 8.0, middle), Vec2::splat(16.0));
            icons::paint(ui.painter(), Icon::Down, icon, *ON_SURFACE_VARIANT);
            right = icon.left() - crate::theme::plugin_metrics::gap(space::S);
            let ink: Color32 = if *chosen { *ON_SURFACE } else { *ACCENT_TEXT };
            let value = one_line(value, regular(text::BODY), ink, rect.width() * 0.6);
            let at = pos2(right - value.size().x, middle - value.size().y / 2.0);
            right = at.x - crate::theme::plugin_metrics::gap(space::M);
            ui.painter().galley(at, value, ink);
        }
        End::Field(width) => {
            right = if beside {
                response.rect.left() - crate::theme::plugin_metrics::gap(space::S)
            } else {
                right - width - crate::theme::plugin_metrics::gap(space::M)
            };
        }
        End::Words(value) => {
            let value = one_line(value, regular(text::BODY), *ON_SURFACE, rect.width() * 0.6);
            let at = pos2(right - value.size().x, middle - value.size().y / 2.0);
            right = if beside {
                // Up to the bar, whose response this is.
                response.rect.left() - crate::theme::plugin_metrics::gap(space::S)
            } else {
                at.x - crate::theme::plugin_metrics::gap(space::M)
            };
            ui.painter().galley(at, value, *ON_SURFACE);
        }
    }
    let left = rect.left() + ROW_PAD;
    let name = one_line(label, semibold(text::BODY), *ON_SURFACE, right - left);
    let explained = (response.has_focus() || response.hovered()) && !hint.is_empty();
    // On a slider under its words there is no line left for more.
    let hint = (explained && (beside || !item.slides())).then(|| {
        one_line(
            hint,
            regular(text::CAPTION),
            *ON_SURFACE_VARIANT,
            right - left,
        )
    });
    let tall = name.size().y + hint.as_ref().map_or(0.0, |h| h.size().y + 1.0);
    let top = middle - tall / 2.0;
    let under = top + name.size().y + 1.0;
    ui.painter().galley(pos2(left, top), name, *ON_SURFACE);
    if let Some(hint) = hint {
        ui.painter()
            .galley(pos2(left, under), hint, *ON_SURFACE_VARIANT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: [Item; 4] = [
        Item::Pick(Pick::Layout),
        Item::Pick(Pick::Resolution),
        Item::Automatic,
        Item::Share,
    ];

    fn walk(two_columns: bool, from: Item, key: Key, column: Side) -> Option<Item> {
        step(&SCREEN, two_columns, from, key, column)
    }

    #[test]
    fn down_goes_through_a_side_to_start_and_up_comes_back_the_same_way() {
        for side in Side::BOTH {
            let rows = side_rows(side);
            assert_eq!(walk(true, Item::Share, Key::ArrowDown, side), Some(rows[0]));
            for pair in rows.windows(2) {
                assert_eq!(walk(true, pair[0], Key::ArrowDown, side), Some(pair[1]));
                assert_eq!(walk(true, pair[1], Key::ArrowUp, side), Some(pair[0]));
            }
            assert_eq!(walk(true, rows[4], Key::ArrowDown, side), Some(Item::Start));
            assert_eq!(walk(true, Item::Start, Key::ArrowUp, side), Some(rows[4]));
            assert_eq!(walk(true, rows[0], Key::ArrowUp, side), Some(Item::Share));
        }
        assert_eq!(
            walk(true, SCREEN[0], Key::ArrowUp, Side::First),
            None,
            "the top bar's"
        );
    }

    #[test]
    fn left_and_right_go_between_the_sides_and_nowhere_else() {
        let (first, second) = (side_rows(Side::First), side_rows(Side::Second));
        for i in 0..5 {
            assert_eq!(
                walk(true, first[i], Key::ArrowRight, Side::First),
                Some(second[i])
            );
            assert_eq!(
                walk(true, second[i], Key::ArrowLeft, Side::Second),
                Some(first[i])
            );
            assert_eq!(
                walk(true, first[i], Key::ArrowLeft, Side::First),
                Some(first[i])
            );
            assert_eq!(
                walk(true, second[i], Key::ArrowRight, Side::Second),
                Some(second[i])
            );
        }
        assert_eq!(
            walk(true, SCREEN[0], Key::ArrowRight, Side::First),
            Some(SCREEN[0])
        );
        assert_eq!(
            walk(true, Item::Start, Key::ArrowDown, Side::First),
            Some(Item::Start)
        );
    }

    #[test]
    fn one_column_is_one_list() {
        let (first, second) = (side_rows(Side::First), side_rows(Side::Second));
        assert_eq!(
            walk(false, first[4], Key::ArrowDown, Side::First),
            Some(second[0])
        );
        assert_eq!(
            walk(false, second[0], Key::ArrowUp, Side::Second),
            Some(first[4])
        );
        assert_eq!(
            walk(false, Item::Share, Key::ArrowDown, Side::Second),
            Some(first[0])
        );
        assert_eq!(
            walk(false, Item::Start, Key::ArrowUp, Side::First),
            Some(second[4])
        );
    }

    #[test]
    fn picking_the_other_sides_pc_trades_the_two() {
        let mut draft = SplitDraft::default();
        (draft.sides[0].host, draft.sides[0].app) = (Some(1), Some(10));
        (draft.sides[1].host, draft.sides[1].app) = (Some(2), Some(20));
        draft.sides[0].audio_output = "TV".into();
        draft.pick_host(Side::First, 2);
        assert_eq!(
            (draft.sides[0].host, draft.sides[0].app),
            (Some(2), Some(20))
        );
        assert_eq!(
            (draft.sides[1].host, draft.sides[1].app),
            (Some(1), Some(10))
        );
        assert_eq!(
            draft.sides[0].audio_output, "TV",
            "the sound stays with the side"
        );
        // A third PC takes the side with no game yet; the same one again changes nothing.
        draft.pick_host(Side::Second, 3);
        assert_eq!((draft.sides[1].host, draft.sides[1].app), (Some(3), None));
        draft.sides[1].app = Some(30);
        draft.pick_host(Side::Second, 3);
        assert_eq!(draft.sides[1].app, Some(30));
        assert_eq!(draft.missing(), None);
    }
}
