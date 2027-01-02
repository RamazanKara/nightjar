//! What every page stands in: the bar with the destinations, Search and the PC picker, the same on every
//! page. A phone has its destinations at the bottom and iPhone Duo in a rail (`tabs`).

use super::design_tokens as t;
use super::frame::{self, Form};
use super::glass;
use super::*;
use egui::Shape;

mod back;
mod head;
mod hints;
mod tabs;
mod tools;
pub(super) use tools::pc_dot;

/// A button of the bar, square.
pub(crate) const BACK_SIZE: f32 = t::SIZE_TOUCH_MIN;
/// How far a quiet icon button reaches past what it lines up with: its glyph stands in the middle.
pub(super) const ICON_OVERHANG: f32 = 13.0;
/// How far a page scrolls under the bar before the bar needs a ground of its own.
pub(super) const GROUND_FROM: f32 = 8.0;
/// How far that ground fades out below the bar.
const GROUND_FADE: f32 = 16.0;
/// Between the bar's groups, and between a phone's Back and its page's title: a ring around one stays clear
/// of the next.
const GAP: f32 = 12.0;
const DEST_GAP: f32 = 2.0;
const DEST_FONT: f32 = 15.0;
const DEST_ICON: f32 = 20.0;

/// A destination of the launcher: what its bar shows, start to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Games,
    /// The selected PC's workstation, while it offers one.
    Work,
    Pcs,
    Settings,
}

impl Place {
    /// Its name in English: the bar translates it, and it is what the button is known by.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Games => en("Games"),
            Self::Work => en("Second desktop"),
            Self::Pcs => en("PCs"),
            Self::Settings => en("Settings"),
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Games => Icon::Gamepad,
            Self::Work => Icon::Work,
            Self::Pcs => Icon::Monitor,
            Self::Settings => Icon::Sliders,
        }
    }

    pub(super) fn id(self) -> Id {
        Id::unique(("nav", self.name()))
    }

    pub(super) fn focus_key(self) -> String {
        format!("top-{}", self.name())
    }
}

/// How the bar's parts share its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
    /// Search is a field with its shortcut, not an icon.
    pub field: bool,
    /// "Nightjar" stands beside the mark.
    pub name: bool,
    /// Every destination has its icon.
    pub icons: bool,
    /// What the PC picker may take.
    pub picker: f32,
    /// Every destination has its word; without, only the current one, and all have their icons.
    pub words: bool,
}

/// The widths the bar's parts take when nothing is left out.
#[derive(Clone, Copy, Debug)]
pub(super) struct Parts<'a> {
    /// The mark and the air after the brand.
    pub mark: f32,
    /// The name beside the mark, with its gap.
    pub name: f32,
    /// Each destination's word, the icon before it with its gap, and the air at both its sides.
    pub words: &'a [f32],
    pub icon: f32,
    pub pads: f32,
    /// Which destination is the current one.
    pub current: Option<usize>,
    pub field: f32,
    pub picker: f32,
    /// Split screen's button beside the picker, with the gap before it; 0 where it is not offered.
    pub split: f32,
    /// Help and Quit, with the gap before them.
    pub tools: f32,
}

/// The mark at the bar's start.
fn mark_size(form: Form) -> f32 {
    if form.is_low() { 26.0 } else { 30.0 }
}

/// Only a window this wide has the search as a field in its bar.
const FIELD_FROM: f32 = 1100.0;

/// The least of the picker: its dot and its chevron.
pub(super) const PICKER_LEAST: f32 = 62.0;

fn bar_width(parts: &Parts<'_>, fit: Fit, named: Option<usize>) -> f32 {
    let places: f32 = (0..parts.words.len())
        .map(|n| parts.pads + place_width(parts, fit, n, named))
        .sum();
    parts.mark
        + if fit.name { parts.name } else { 0.0 }
        + places
        + parts.words.len().saturating_sub(1) as f32 * DEST_GAP
        + GAP
        + if fit.field { parts.field } else { BACK_SIZE }
        + if fit.picker > 0.0 {
            GAP + fit.picker
        } else {
            0.0
        }
        + parts.split
        + parts.tools
}

/// What a bar `room` wide keeps. It drops what is said twice first: Search folds to its icon, the name
/// beside the mark goes, the destinations give up their icons, then the picker cuts its PC's name. Only a
/// window too narrow for all their words shows the destinations as icons.
pub(super) fn fit(parts: &Parts<'_>, room: f32, field_offered: bool) -> Fit {
    let used = |fit| bar_width(parts, fit, None);
    let cut_picker = |fit: Fit| {
        let over = (used(fit) - room).max(0.0);
        let least = PICKER_LEAST.min(fit.picker);
        Fit {
            picker: (fit.picker - over).max(least),
            ..fit
        }
    };
    let mut fit = Fit {
        field: field_offered,
        name: true,
        icons: true,
        picker: parts.picker,
        words: true,
    };
    if used(fit) > room {
        fit.field = false;
    }
    if used(fit) > room {
        fit.name = false;
    }
    if used(fit) > room {
        fit.icons = false;
    }
    let cut = cut_picker(fit);
    if used(cut) <= room + 0.5 {
        return cut;
    }
    cut_picker(Fit {
        icons: true,
        words: false,
        ..fit
    })
}

/// How wide a destination is between its sides: its icon, its word, or both.
fn place_width(parts: &Parts<'_>, fit: Fit, n: usize, named: Option<usize>) -> f32 {
    let worded = fit.words || parts.current == Some(n) || named == Some(n);
    let icon = if fit.icons { parts.icon } else { 0.0 };
    let width = match (fit.icons, worded) {
        (_, true) => icon + parts.words[n],
        (true, false) => DEST_ICON,
        (false, false) => 0.0,
    };
    // A short word alone is still as wide as a finger needs.
    width.max(BACK_SIZE - parts.pads)
}

pub(super) fn measure(ui: &Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

/// Whether Home offers split screen: on a computer (`split_screen::OFFERED`, and not in the LG TV app,
/// which has one stream), with a paired PC for each side.
fn splits_screen(launcher: &Launcher, view: &View<'_>) -> bool {
    super::split_screen::OFFERED
        && !launcher.tv
        && view
            .hosts
            .list
            .iter()
            .filter(|h| h.paired() && launcher.in_library(h))
            .nth(1)
            .is_some()
}

/// The layer of the bar over every page.
fn bar_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Middle, Id::unique("top-bar"))
}

fn sense(blocked: bool) -> Sense {
    if blocked {
        Sense::hover()
    } else {
        Sense::click()
    }
}

/// The neutral ground of the current destination, gliding from one to the next.
/// `slid` is how far the bar itself is up, which the mark follows at once.
fn paint_mark(ui: &Ui, key: Id, rect: Rect, slid: f32, r: f32) {
    let ctx = ui.ctx();
    let along = |salt: &str, at: f32| spring::glide(ctx, key.with(salt), at);
    let rect = rect.translate(vec2(0.0, slid));
    let rect = Rect::from_min_max(
        pos2(along("left", rect.left()), along("top", rect.top())),
        pos2(along("right", rect.right()), along("bottom", rect.bottom())),
    )
    .translate(vec2(0.0, -slid));
    let mut out = Vec::new();
    Tone::Selected.paint(
        &mut out,
        ctx,
        rect,
        crate::theme::plugin::control(r, rect.height()),
    );
    ui.painter().extend(out);
}

/// `ground` in the page's colour, so nothing beneath it shows, and a fade below it.
pub(super) fn lay_ground(painter: &egui::Painter, ground: Rect) {
    let canvas = frame::canvas(painter.ctx());
    painter.rect_filled(ground, 0.0, canvas);
    let mut fade = egui::epaint::Mesh::default();
    for (y, color) in [
        (ground.bottom(), canvas),
        (ground.bottom() + GROUND_FADE, Color32::TRANSPARENT),
    ] {
        fade.colored_vertex(pos2(ground.left(), y), color);
        fade.colored_vertex(pos2(ground.right(), y), color);
    }
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(1, 3, 2);
    painter.add(fade);
}

/// Where the ground ends, from the window's top.
fn ground_end(ctx: &egui::Context) -> f32 {
    if Form::of(ctx) == Form::Phone {
        safe_area::safe_area(ctx).top
    } else {
        frame::bar_end(ctx)
    }
}

/// The highest a stage's words show on a page that has `scrolled` so far: under the bar's ground and its fade,
/// or where the bar goes with the page, at the window's top. That is for a TV and a controller, whose focus
/// decides where a page rests. With a mouse or a finger words pass beneath the bar like the rest of the page.
pub(super) fn words_from(ctx: &egui::Context, scrolled: f32) -> f32 {
    let top = ctx.content_rect().top();
    if frame::bar_slides(ctx) {
        return top;
    }
    let end = ground_end(ctx);
    let by_focus = Form::of(ctx) == Form::Tv || frame::hints_at(ctx).is_some();
    if by_focus && end > 0.0 && scrolled > GROUND_FROM {
        top + end + GROUND_FADE
    } else {
        f32::NEG_INFINITY
    }
}

impl Launcher {
    /// The destinations, start to end.
    pub(super) fn places(&self) -> Vec<Place> {
        let work = self.work_offer.map(|_| Place::Work);
        [
            Some(Place::Games),
            work,
            Some(Place::Pcs),
            Some(Place::Settings),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The destination this page belongs to. Help and split screen belong to none: each has a button
    /// of its own.
    pub(super) fn place(&self) -> Option<Place> {
        match self.screen {
            Screen::Home | Screen::Apps(_) if self.work_host.is_some() => Some(Place::Work),
            Screen::Home | Screen::AllGames | Screen::Game { .. } | Screen::Apps(_) => {
                Some(Place::Games)
            }
            Screen::Hosts | Screen::HostDetails(_) | Screen::Files(_) | Screen::UsbDevices(_) => {
                Some(Place::Pcs)
            }
            Screen::Help | Screen::SplitScreen => None,
            _ => Some(Place::Settings),
        }
    }

    /// The ground under what is fixed on top once the page has scrolled beneath it: the bar, on a phone its
    /// status bar. It fades out below, and is drawn on the page's own layer after the page: the bar is over
    /// it, the page and its focus ring under it.
    pub(super) fn paint_ground(&self, page: &Ui) {
        let ctx = page.ctx();
        // Nothing passes beneath a bar that goes with the page.
        if frame::bar_slides(ctx) {
            return;
        }
        let end = ground_end(ctx);
        if self.page_scrolled <= GROUND_FROM || end <= 0.0 {
            return;
        }
        let screen = ctx.content_rect();
        let ground = screen.with_max_y(screen.top() + end);
        lay_ground(&ctx.layer_painter(page.layer_id()), ground);
    }

    /// The bar, in an area above the page: the page scrolls beneath it, and the pointer and the focus
    /// reach it first. It has no ground of its own until something is under it. A phone has none: its
    /// destinations are at the bottom, and what its pages have on top is their own.
    pub(super) fn top_bar(
        &mut self,
        page: &mut Ui,
        view: &View<'_>,
        logo: egui::TextureId,
        blocked: bool,
        commands: &mut Vec<Command>,
    ) {
        let ctx = page.ctx().clone();
        let screen = ctx.content_rect();
        let form = Form::of(&ctx);
        self.search_in_bar = false;
        // A TV's hidden bar: only its mark shows, and it is drawn unseen for the focus to find it.
        let (mut waits, mut unseen) = (false, false);
        if form != Form::Phone && !blocked {
            self.walk_game_page(&ctx);
        }
        if !blocked {
            self.walk_front(&ctx);
        }
        if form != Form::Phone
            && let Some(look) = &self.plugins.look
        {
            let recipe = match self.screen {
                Screen::Home => Some(&look.parts.home),
                Screen::Game { .. } => Some(&look.parts.game),
                _ => None,
            };
            // Up from the top of the stage goes to navigation, and on a TV reveals it. It stays for a reader, pointer
            // or while any item in the bar holds focus.
            let hidden = recipe.is_some_and(|p| p.bar == nightjar_policy::plugin::Bar::Hidden);
            let title = ctx.memory(|m| m.has_focus(Id::unique("hero-cover")));
            let home_action = matches!(self.screen, Screen::Home)
                && home::HeroActions::focused(&ctx)
                    .is_some_and(|key| home::HeroActions::read(&ctx).below(key) != Some(true));
            // On a phone held sideways no part of the bar stands over the buttons beside Play.
            let beside = home_action
                && self.slims(&ctx)
                && home::HeroActions::focused(&ctx) != Some("hero-play");
            // Play is where the bar's Down goes: on Home once there is a game on the stage.
            let play = match self.screen {
                Screen::Home => self.hero.as_ref().map(|_| "hero-play"),
                Screen::Game { .. } => Some("play"),
                _ => None,
            };
            // One swipe out of the games ends on the stage: the bar takes a press of its own.
            let goes_on = self.walk.up_goes_on(&ctx);
            if !blocked && self.tv && hidden && home_action && goes_on {
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp));
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            } else if !blocked
                && (title || beside || hidden && home_action)
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp))
            {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                self.restore_key = Some(Place::Games.focus_key());
                self.page_to_top = ToTop::Glide;
            } else if !blocked
                && let Some(play) = play
                && self
                    .walk
                    .at(&self.focused_key)
                    .is_some_and(|key| key.starts_with("top-"))
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
            {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                self.restore_key = Some(play.into());
            }
            waits = self.tv && hidden;
            if waits && !blocked && !view.hosts.list.is_empty() {
                self.walk_bar_gap(&ctx);
            }
            if waits {
                let on_bar = |key: &Option<String>| {
                    key.as_deref().is_some_and(|key| key.starts_with("top-"))
                };
                let edge = frame::bar_end(&ctx);
                let focused = ctx.memory(|m| m.focused());
                let on_control = focused.is_some_and(|id| {
                    self.places().iter().any(|place| place.id() == id)
                        || [
                            Id::unique("top-pc"),
                            Id::unique("top-search-button"),
                            Id::unique("top-split-screen"),
                            Id::unique(("nav", en("Help"))),
                            Id::unique("top-power"),
                        ]
                        .contains(&id)
                });
                unseen = !on_control
                    && !on_bar(&self.restore_key)
                    && !on_bar(&self.focused_key)
                    && ctx
                        .accesskit_node_builder(page.unique_id(), |_| ())
                        .is_none()
                    && !ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y <= edge));
                self.walk.bar = !unseen;
                if unseen {
                    self.waiting_mark(&ctx, logo);
                    if self.restore_key.is_none() && !ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
                        return;
                    }
                }
            }
        }
        if !blocked
            && !ctx.text_edit_focused()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::K))
        {
            self.open_search();
        }
        if form == Form::Phone {
            return;
        }
        let (left, right) = frame::margins(&ctx);
        let band = frame::bar_band(&ctx);
        let bar = Rect::from_min_max(
            pos2(screen.left() + left, screen.top() + band.min),
            pos2(
                (screen.right() - right).max(screen.left() + left + 120.0),
                screen.top() + band.max,
            ),
        )
        .translate(vec2(0.0, -self.bar_slid(&ctx)));
        egui::Area::new(Id::unique("top-bar"))
            .accessibility_parent(page.unique_id())
            .order(egui::Order::Middle)
            .fixed_pos(bar.min)
            .constrain(false)
            .show(&ctx, |ui| {
                if blocked {
                    ui.visuals_mut().disabled_alpha = 1.0;
                    ui.disable();
                }
                if unseen {
                    ui.set_opacity(0.0);
                }
                ui.set_min_size(bar.size());
                self.wide_bar(ui, bar, form, view, logo, waits, blocked, commands);
            });
    }

    /// Sideways between the last destination and Search. The gap is wide, and a button of the page under it may be nearer.
    fn walk_bar_gap(&mut self, ctx: &egui::Context) {
        let last = self.places().last().map(|place| place.focus_key());
        let (key, next) = match self.walk.at(&self.focused_key) {
            Some("top-search") => (Key::ArrowLeft, last),
            at if at.is_some() && at == last.as_deref() => {
                (Key::ArrowRight, Some("top-search".to_owned()))
            }
            _ => return,
        };
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.restore_key = next;
        }
    }

    /// The mark of a TV's hidden bar, where the bar has it. It goes up with the page, so it is never over a game.
    fn waiting_mark(&self, ctx: &egui::Context, logo: egui::TextureId) {
        let screen = ctx.content_rect();
        let band = frame::bar_band(ctx);
        let mark = mark_size(Form::of(ctx));
        let at = Rect::from_center_size(
            pos2(
                screen.left() + frame::margins(ctx).0 + mark / 2.0,
                screen.top() + band.center() - self.bar_slid(ctx),
            ),
            Vec2::splat(mark),
        );
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            Id::unique("bar-waiting-mark"),
        ))
        .image(logo, at, uv, Color32::WHITE);
    }

    /// How far the bar is up with the page. It keeps its place over the page's first row wherever that is, so
    /// Up never finds it before a row in between.
    fn bar_slid(&self, ctx: &egui::Context) -> f32 {
        if frame::bar_slides(ctx) {
            self.page_scrolled
        } else {
            0.0
        }
    }

    /// The row on top of a phone's Games and Work, which scrolls with them: the PC picker at the start, Search
    /// at the end, then Quit where the window may have no button of its own for it. `top` is where the window
    /// starts on the page.
    pub(super) fn phone_row(&mut self, ui: &mut Ui, view: &View<'_>, top: f32) {
        if Form::of(ui.ctx()) != Form::Phone || view.hosts.list.is_empty() {
            return;
        }
        let bar = self.phone_top(ui, top);
        let mut end = bar.right();
        let quit = self.quits_here().then(|| {
            end += ICON_OVERHANG;
            let rect = square(end, bar);
            end = rect.left();
            rect
        });
        // The Search path ends 8 pt to the right of centre inside a 48 pt touch target.
        if crate::theme::plugin::art_page() && quit.is_none() {
            end += bar.height() / 2.0 - 8.0;
        }
        let search = square(end, bar);
        let split = splits_screen(self, view);
        let split_w = if split { GAP + bar.height() } else { 0.0 };
        let room = search.left() - GAP - bar.left() - split_w;
        let width = self.picker_width(ui, view).min(room);
        let mut picker = Rect::from_min_size(bar.min, vec2(width, bar.height()));
        let mut split_end = picker.right() + split_w;
        if crate::theme::plugin::art_page() {
            // Its dot starts with the page, not its field, which nobody sees. Without fields the two icons belong together.
            picker = picker.translate(vec2(-tools::BARE_PAD, 0.0));
            split_end = search.left() - GAP;
        }
        self.pc_picker(ui, picker, view);
        if split {
            self.split_button(ui, square(split_end, bar));
        }
        self.search_button(ui, search, false);
        if let Some(rect) = quit {
            self.quit_button(ui, rect);
        }
    }

    /// The row on top of a phone's page.
    fn phone_top(&self, ui: &Ui, top: f32) -> Rect {
        let band = frame::bar_band(ui.ctx());
        let page = ui.max_rect();
        Rect::from_min_max(
            pos2(page.left(), top + band.min),
            pos2(page.right(), top + band.max),
        )
    }

    /// Search at the end of the top row of a phone's page below the top level.
    pub(super) fn phone_search(&mut self, ui: &mut Ui, top: f32) {
        let row = self.phone_top(ui, top);
        self.search_button(ui, square(row.right(), row), false);
    }

    #[allow(clippy::too_many_arguments)]
    fn wide_bar(
        &mut self,
        ui: &mut Ui,
        bar: Rect,
        form: Form,
        view: &View<'_>,
        logo: egui::TextureId,
        waits: bool,
        blocked: bool,
        commands: &mut Vec<Command>,
    ) {
        let low = form.is_low();
        let narrow = frame::is_narrow(ui.ctx());
        let brand = |size| egui::FontId::new(size, egui::FontFamily::Name("bold".into()));
        let mark = mark_size(form);
        let (name_font, name_gap, after) = if low {
            (brand(17.0), 8.0, 16.0)
        } else if narrow {
            (brand(19.0), 10.0, 8.0)
        } else {
            (brand(19.0), 10.0, 24.0)
        };
        // High contrast sets the current destination bold. All of them keep the room for it, so nothing moves.
        let dest_font = |on: bool| {
            if on && high_contrast() {
                bold(DEST_FONT)
            } else {
                semibold(DEST_FONT)
            }
        };
        let (pad, icon_gap) = if low { (12.0, 8.0) } else { (14.0, 9.0) };
        // iPhone Duo has its destinations in the rail.
        let places = if safe_area::duo(ui.ctx()).is_some() {
            Vec::new()
        } else {
            self.places()
        };
        let current = places.iter().position(|p| Some(*p) == self.place());
        let words: Vec<f32> = places
            .iter()
            .map(|p| measure(ui, tr(p.name()), dest_font(true)))
            .collect();
        // With no PC yet there is nothing to find or to pick.
        let pcs = !view.hosts.list.is_empty();
        let help = !self.tv && !self.ios;
        let quit = self.quits_here();
        let quiet = f32::from(u8::from(help) + u8::from(quit));
        let parts = Parts {
            mark: mark + after,
            name: if waits {
                0.0
            } else {
                name_gap + measure(ui, "Nightjar", name_font.clone())
            },
            words: &words,
            icon: DEST_ICON + icon_gap,
            pads: 2.0 * pad,
            current,
            field: if pcs { tools::FIELD_W } else { 0.0 },
            picker: if pcs {
                self.picker_width(ui, view)
            } else {
                0.0
            },
            split: if splits_screen(self, view) {
                GAP + bar.height()
            } else {
                0.0
            },
            tools: if quiet > 0.0 {
                GAP / 2.0 + quiet * BACK_SIZE - ICON_OVERHANG
            } else {
                0.0
            },
        };
        // Over artwork nothing in the bar has a field, and the mark alone says whose app it is.
        let art = crate::theme::plugin::art_page();
        let field = !art && !low && pcs && ui.ctx().content_rect().width() >= FIELD_FROM;
        // A TV's hidden bar says little: its mark alone, which stays when the bar goes, and beside the current destination's
        // word only the one of the button with the focus.
        let focused = |id: Id| waits && ui.memory(|m| m.has_focus(id));
        let named = places.iter().position(|place| focused(place.id()));
        let mut fit = if waits {
            Fit {
                name: false,
                words: false,
                icons: true,
                field: false,
                picker: if focused(Id::unique("top-pc")) {
                    parts.picker
                } else {
                    parts.picker.min(PICKER_LEAST)
                },
            }
        } else {
            fit(&parts, bar.width(), field)
        };
        let slim = self.slims(ui.ctx());
        let mut parts = parts;
        if waits {
            let excess = (bar_width(&parts, fit, named) - bar.width()).max(0.0);
            fit.picker = (fit.picker - excess).max(fit.picker.min(PICKER_LEAST));
        } else if art {
            (fit.name, fit.icons) = (false, !fit.words);
        } else if slim {
            // The name of the game stands between the two ends of the bar.
            (fit.name, fit.words, fit.icons) = (false, false, true);
            parts.current = None;
        }
        let mut x = bar.left();
        let at = Rect::from_center_size(pos2(x + mark / 2.0, bar.center().y), Vec2::splat(mark));
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        ui.painter().image(logo, at, uv, Color32::WHITE);
        x += mark;
        if fit.name {
            let ink = *ON_SURFACE;
            let word = ui
                .painter()
                .layout_job(egui::text::LayoutJob::single_section(
                    "Nightjar".to_owned(),
                    egui::TextFormat {
                        extra_letter_spacing: -0.3,
                        ..egui::TextFormat::simple(name_font, ink)
                    },
                ));
            x += name_gap;
            let y = bar.center().y - word.size().y / 2.0;
            let width = word.size().x;
            ui.painter().galley(pos2(x, y), word, ink);
            x += width;
        }
        x += after;
        let slots: Vec<Rect> = words
            .iter()
            .enumerate()
            .map(|(n, _)| {
                let width = parts.pads + place_width(&parts, fit, n, named);
                let slot = Rect::from_min_size(pos2(x, bar.top()), vec2(width, bar.height()));
                x += width + DEST_GAP;
                slot
            })
            .collect();
        if let Some(slot) = current.map(|n| slots[n]).filter(|_| !art) {
            let key = Id::unique(("bar-mark", fit.words, fit.icons, places.len()));
            paint_mark(
                ui,
                key,
                slot,
                self.bar_slid(ui.ctx()),
                crate::theme::plugin_metrics::control(t::RADIUS_CONTROL),
            );
        }
        for (n, (place, slot)) in places.iter().zip(&slots).enumerate() {
            let on = current == Some(n);
            let worded = fit.words || on && !slim || named == Some(n);
            let response = self.destination(ui, *place, *slot, *slot, on, blocked, |ui, feel| {
                let lit = on || feel.hovered || feel.focused;
                let ink = if lit {
                    *ON_SURFACE
                } else {
                    *ON_SURFACE_VARIANT
                };
                let mut left = slot.left() + pad;
                if fit.icons {
                    let icon = Rect::from_min_size(
                        pos2(left, slot.center().y - DEST_ICON / 2.0),
                        Vec2::splat(DEST_ICON),
                    );
                    icons::paint(ui.painter(), place.icon(), icon, ink);
                    left = icon.right() + icon_gap;
                }
                if worded {
                    let word = tr(place.name()).to_owned();
                    let word = ui.painter().layout_no_wrap(word, dest_font(on), ink);
                    let at = pos2(left, slot.center().y - word.size().y / 2.0);
                    let size = word.size();
                    ui.painter().galley(at, word, ink);
                    if art && on {
                        underline(ui, at, size, ink);
                    }
                }
            });
            // They stand closer to each other than a ring around one reaches.
            if response.has_focus() {
                focus_ring_inside(
                    ui.painter(),
                    *slot,
                    crate::theme::plugin_metrics::control_u8(radius::CONTROL),
                );
            }
            let response = if worded {
                response
            } else {
                response.on_hover_text(tr(place.name()))
            };
            if self.activate_place(*place, &response) {
                self.go_place(ui, *place, commands);
            }
        }
        self.bar_end_group(ui, bar, view, fit, (pcs, help, quit), commands);
    }

    /// The bar's end, laid out from its edge back and registered in reading order.
    #[allow(clippy::too_many_arguments)]
    fn bar_end_group(
        &mut self,
        ui: &mut Ui,
        bar: Rect,
        view: &View<'_>,
        fit: Fit,
        (pcs, help, quit): (bool, bool, bool),
        commands: &mut Vec<Command>,
    ) {
        let mut end = bar.right();
        let bare = crate::theme::plugin::art_page();
        let show_split = splits_screen(self, view);
        if help || quit {
            end += ICON_OVERHANG;
        } else if bare && show_split {
            // Split has a slightly wider path than Search.
            end += bar.height() / 2.0 - 9.0;
        }
        let mut tool = |shown: bool| {
            shown.then(|| {
                let rect = square(end, bar);
                end = rect.left();
                rect
            })
        };
        let quit = tool(quit);
        let help = tool(help);
        if quit.is_some() || help.is_some() {
            end -= GAP / 2.0;
        }
        let split = show_split.then(|| {
            let rect = square(end, bar);
            end = rect.left() - GAP;
            rect
        });
        if pcs {
            if bare && quit.is_none() && help.is_none() && split.is_none() {
                // Its name ends with the page, not its field, which nobody sees.
                end += tools::BARE_PAD;
            }
            let picker =
                Rect::from_min_max(pos2(end - fit.picker, bar.top()), pos2(end, bar.bottom()));
            end = picker.left() - GAP;
            let width = if fit.field {
                tools::FIELD_W
            } else {
                bar.height()
            };
            let search = Rect::from_min_max(pos2(end - width, bar.top()), pos2(end, bar.bottom()));
            self.search_in_bar = fit.field;
            self.search_button(ui, search, fit.field);
            self.pc_picker(ui, picker, view);
        }
        if let Some(rect) = split {
            self.split_button(ui, rect);
        }
        if let Some(rect) = help {
            let on = self.screen == Screen::Help;
            if self.help_button(ui, rect, on) && !on {
                self.go_destination(Screen::Help, commands);
            }
        }
        if let Some(rect) = quit {
            self.quit_button(ui, rect);
        }
    }

    /// One destination's button, wherever its form puts it: `slot` takes the press, `lift` shows the pointer
    /// over it, `paint` draws the rest.
    #[allow(clippy::too_many_arguments)]
    fn destination(
        &mut self,
        ui: &mut Ui,
        place: Place,
        slot: Rect,
        lift: Rect,
        on: bool,
        blocked: bool,
        paint: impl FnOnce(&mut Ui, glass::Feel),
    ) -> Response {
        let response = ui
            .interact(slot, place.id(), sense(blocked))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, !blocked, on, tr(place.name()))
        });
        self.focus_chrome(&response, &place.focus_key());
        let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
        if !on {
            let mut out = Vec::new();
            paint_lift(
                &mut out,
                ui.ctx(),
                lift,
                crate::theme::plugin_metrics::control(t::RADIUS_CONTROL),
                feel.lift,
            );
            ui.painter().extend(out);
        }
        paint(ui, feel);
        response
    }

    /// Opens a destination as its button does. Games and Work are two sides of one page: which one shows is
    /// remembered for each PC.
    pub(super) fn go_place(&mut self, ui: &mut Ui, place: Place, commands: &mut Vec<Command>) {
        let work = match place {
            Place::Pcs => return self.go_destination(Screen::Hosts, commands),
            Place::Settings => return self.go_destination(Screen::Settings, commands),
            Place::Games => false,
            Place::Work => true,
        };
        let here = matches!(self.screen, Screen::Home | Screen::Apps(_));
        if here && work == self.work_host.is_some() {
            // Games on a PC's own library leads to all of them; elsewhere the page goes to its top.
            if !work && self.screen != Screen::Home {
                self.go_destination(Screen::Home, commands);
            } else {
                self.page_to_top = ToTop::Glide;
            }
        } else if here && let Some(host) = self.work_offer {
            self.select_side(ui, host, work, commands);
        } else {
            self.ask_side(work);
            self.go_destination(Screen::Home, commands);
        }
    }

    /// The bar's own [`Self::focus_item`]: remembered and restored like any item, but it floats, so
    /// nothing scrolls to it.
    pub(super) fn focus_chrome(&mut self, response: &Response, key: &str) {
        // Focus moved by the arrow keys never reads as gained: a new key is what tells.
        if response.has_focus() && self.focused_key.as_deref() != Some(key) {
            self.focused_key = Some(key.to_owned());
            self.page_to_top = ToTop::Glide;
        }
        if self.restore_key.as_deref() == Some(key) {
            self.restore_key = None;
            self.focus_screen = false;
            response.request_focus();
        }
    }

    /// Opens the search: All games is where it looks, so that page opens with the field focused.
    pub(super) fn open_search(&mut self) {
        self.search_open = true;
        self.search_focus = true;
        if self.screen != Screen::AllGames {
            self.library_filter = console::LibraryFilter::All;
            self.search_pushed = true;
            self.open(Screen::AllGames);
        }
        self.focus_screen = false;
    }

    /// Escape in the search: the words go, and a page opened for the search goes with them, the focus
    /// back where it was. True when it took the key.
    pub(super) fn escape_library_search(&mut self) -> bool {
        if self.screen != Screen::AllGames || !self.search_open {
            return false;
        }
        let pushed = std::mem::take(&mut self.search_pushed);
        self.search_open = false;
        self.library_query.clear();
        if pushed {
            self.leave();
        } else {
            self.focus_screen = true;
        }
        true
    }

    /// Enter on an empty field: as Escape, without leaving the page's filter or focus behind.
    pub(super) fn close_search(&mut self) {
        // The page stays, so it is no longer one a later Escape leaves.
        self.search_pushed = false;
        self.search_open = false;
        self.library_query.clear();
        self.focus_screen = true;
    }
}

/// What marks the chosen word where it stands right on artwork: a line under it, `size` being the word's at `at`.
pub(super) fn underline(ui: &Ui, at: Pos2, size: Vec2, ink: Color32) {
    let line = Rect::from_min_size(at + vec2(0.0, size.y + 2.0), vec2(size.x, 2.0));
    ui.painter().rect_filled(line, 1.0, ink);
}

/// A square button of the bar ending at `end`.
fn square(end: f32, bar: Rect) -> Rect {
    Rect::from_min_max(pos2(end - bar.height(), bar.top()), pos2(end, bar.bottom()))
}
