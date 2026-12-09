//! The PCs page: a large card per PC, with a small screen on a stand, one line of state and one
//! action. The screen, the word and the action all say the same thing.

use super::design_tokens as t;
use super::first_run::first_run_of;
use super::*;
use super::{glass, spring};
use egui::Shape;
use nightjar_policy::internet_path::InternetPath;

mod glyph;
pub(super) use glyph::{display_well, well_under};

const PC_CARD_H: f32 = 216.0;
const PC_CARD_PAD: f32 = 22.0;
const SCREEN_W: f32 = 132.0;
const ACTION_H: f32 = 48.0;
const HOVER_RISE: f32 = 2.0;
/// Where the PCs' cards start below the page's title.
const TITLE_GAP: f32 = 18.0;
/// Art on a PC's screen sits a little below its middle, where a cover's picture is.
const FACE_ART_Y: f32 = 0.58;
/// An asleep PC's dark screen, what the stage shows through it.
const FACE_OFF: Color32 = Color32::from_rgba_premultiplied(26, 27, 31, 56);
const MORE_DOTS_R: f32 = 1.9;
const MORE_DOTS_APART: f32 = 6.0;

/// The one thing a PC's card offers. Selecting the card itself does what it always did
/// ([`host_clicked`]), so a quick resume or a look at an asleep PC's covers stays a click away.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PcAction {
    Resume(i32),
    Open,
    Wake,
    TryAgain,
    Pair,
}

pub(super) fn pc_action(host: &Host) -> PcAction {
    match (host.reach, host.paired()) {
        (Reach::Offline, _) if host.record.can_wake() => PcAction::Wake,
        (Reach::Offline, _) => PcAction::TryAgain,
        (_, false) => PcAction::Pair,
        (_, true) => running_entry(host).map_or(PcAction::Open, |app| PcAction::Resume(app.id)),
    }
}

impl PcAction {
    pub(super) fn words(self) -> &'static str {
        match self {
            Self::Resume(_) => tr("Resume"),
            Self::Open => tr("Open"),
            Self::Wake => tr("Wake up"),
            Self::TryAgain => tr("Try again"),
            Self::Pair => tr("Pair"),
        }
    }

    pub(super) fn icon(self) -> Option<Icon> {
        match self {
            Self::Resume(_) => Some(Icon::Play),
            Self::Open => Some(Icon::Grid),
            Self::Wake => Some(Icon::Power),
            Self::TryAgain => Some(Icon::Refresh),
            Self::Pair => None,
        }
    }

    pub(super) fn command(self, id: u64) -> Command {
        match self {
            Self::Resume(app) => Command::Launch {
                host: id,
                app,
                resume: true,
            },
            Self::Open => Command::OpenApps(id),
            Self::Wake => Command::Wake(id),
            Self::TryAgain => Command::Refresh(id),
            Self::Pair => Command::Pair(id),
        }
    }
}

/// The line under a PC's name.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum PcLine {
    Running(String),
    Online,
    /// Online through the internet rather than the local network: the words name the path.
    Away(String),
    Offline,
    NotPaired,
    Checking,
}

pub(super) fn pc_line_of(host: &Host) -> PcLine {
    match (host.reach, host.paired()) {
        (Reach::Offline, _) if host.checking => PcLine::Checking,
        (Reach::Offline, _) => PcLine::Offline,
        (Reach::Unknown, _) => PcLine::Checking,
        (Reach::Online, false) => PcLine::NotPaired,
        (Reach::Online, true) => match host.running_app() {
            Some(_) => PcLine::Running(at_sentence_start(&running_name(host))),
            None => match host.path() {
                Some(path) if path != InternetPath::Lan => {
                    PcLine::Away(trf("Online · {}", &[&tr(path_words(path))]))
                }
                _ => PcLine::Online,
            },
        },
    }
}

/// Why an offline PC did not answer (the last check's error, with its next step), while it is not
/// being checked again.
pub(super) fn offline_reason(host: &Host) -> Option<&str> {
    (host.reach == Reach::Offline && !host.checking)
        .then_some(host.error.as_deref())
        .flatten()
}

/// The words for a path to a PC (`nightjar_core::internet`), to translate where shown.
pub(super) fn path_words(path: InternetPath) -> &'static str {
    match path {
        InternetPath::Lan => en("Local network"),
        InternetPath::Ipv6 => en("Internet (IPv6)"),
        InternetPath::MappedIpv4 => en("Internet (forwarded port)"),
        InternetPath::Punched => en("Internet (direct path)"),
    }
}

impl PcLine {
    pub(super) fn words(&self) -> &str {
        match self {
            Self::Running(game) => game,
            Self::Away(words) => words,
            Self::Online => tr("Online"),
            Self::Offline => tr("Offline"),
            Self::NotPaired => tr("Not paired"),
            Self::Checking => tr("Checking…"),
        }
    }
}

/// The part of art of size `art` a PC's screen shows: all it can, a little below the art's middle.
pub(super) fn face_uv(art: Vec2, face: Vec2) -> Rect {
    let uv = cover_uv(art, face);
    let spare = 1.0 - uv.height();
    uv.translate(vec2(0.0, spare * FACE_ART_Y - uv.top()))
}

/// Keeps a point inside a rounded rect: the nearest point of it, for a point outside.
fn into_rounded(rect: Rect, r: f32, p: Pos2) -> Pos2 {
    let inner = rect.shrink(r);
    let nearest = pos2(
        p.x.clamp(inner.left(), inner.right()),
        p.y.clamp(inner.top(), inner.bottom()),
    );
    let away = p - nearest;
    if away.length() <= r {
        p
    } else {
        nearest + away.normalized() * r
    }
}

/// The game a PC's card shows on its screen, as Android's PC tile does: the one it runs, else the
/// last this device played there. None for a PC that is away or not paired. The id its cover is
/// kept under: a library game is found again by its install id, which outlasts a changed app id.
pub(super) fn card_game(host: &Host, recents: &[crate::config::Recent]) -> Option<i32> {
    if host.reach == Reach::Offline || !host.paired() {
        return None;
    }
    if let Some(app) = host.running_app() {
        return Some(app);
    }
    let unique = host.record.unique_id.as_str();
    let last = recents
        .iter()
        .filter(|r| !unique.is_empty() && r.host == unique)
        .max_by_key(|r| r.at)?;
    let listed = host
        .library()
        .and_then(|l| {
            l.games
                .iter()
                .find(|g| !last.install_id.is_empty() && g.install_id == last.install_id)
        })
        .map(|g| g.app_id as i32);
    Some(listed.unwrap_or(last.app_id as i32))
}

/// A small screen on a stand, in the state of its PC, showing `game`'s cover once it is here
/// ([`card_game`]). `face` is the screen's rect; the stand hangs below it.
fn monitor(
    ui: &Ui,
    out: &mut Vec<Shape>,
    host: &Host,
    game: Option<i32>,
    face: Rect,
    reveal_id: Id,
) {
    use nightjar_policy::tile::{tile_pair, title_hash};
    let ctx = ui.ctx();
    let w = face.width();
    let r = (w * 0.075).max(5.0);
    let offline = host.reach == Reach::Offline;
    let flat = high_contrast();
    if !offline && !flat {
        glass::soft(
            out,
            ctx,
            face.translate(vec2(0.0, 6.0)),
            r,
            16.0,
            Color32::from_black_alpha(71),
        );
    }
    let art = game
        .filter(|_| !offline && host.paired())
        .and_then(|app| host.art.get(&app))
        .and_then(|art| match art {
            Art::Ready(texture) => Some(texture),
            Art::Loading | Art::Missing | Art::Dropped => None,
        });
    if let Some(texture) = art {
        crate::hosts::cover_used(ctx, texture);
    }
    let name = host.display_name();
    if offline {
        glass::solid(out, ctx, face, r, if flat { *SURFACE } else { FACE_OFF });
    } else {
        let (top, bottom) = tile_colors(tile_pair(title_hash(name)));
        let fill = glass::gradient(face, 165.0, &[(0.0, top), (1.0, bottom)]);
        glass::shaded(out, ctx, face, r, &[], &fill);
        // The disc of a no-art tile, cut by the screen's round edge. Under art it never shows.
        if art.is_none() {
            let radius = 0.35 * w;
            let center = pos2(
                face.left() + 0.42 * w + radius,
                face.top() + 0.2 * face.height() + radius,
            );
            let edge: Vec<Pos2> = (0..96)
                .map(|i| {
                    let a = i as f32 / 96.0 * std::f32::consts::TAU;
                    into_rounded(face, r, center + radius * vec2(a.cos(), a.sin()))
                })
                .collect();
            out.push(Shape::convex_polygon(
                edge,
                Color32::WHITE.gamma_multiply(t::TILE_DISC_ALPHA),
                Stroke::NONE,
            ));
        }
    }
    if let Some(texture) = art {
        let seconds = if ui.style().animation_time > 0.0 {
            t::MOTION_COVER_IN_MS as f32 / 1000.0
        } else {
            0.0
        };
        let reveal = ctx.animate_bool_with_time(reveal_id, true, seconds);
        let tint = Color32::WHITE.gamma_multiply(reveal);
        glass::image(
            out,
            ctx,
            face,
            r,
            texture.id(),
            face_uv(texture.size_vec2(), face.size()),
            tint,
        );
    } else {
        ctx.animate_bool_with_time(reveal_id, false, 0.0);
    }
    let glyph = if offline {
        Some((Icon::Moon, *ON_SURFACE_VARIANT))
    } else if !host.paired() {
        Some((Icon::Lock, Color32::WHITE))
    } else {
        None
    };
    if let Some((icon, ink)) = glyph {
        out.extend(icons::shapes(
            icon,
            Rect::from_center_size(face.center(), Vec2::splat((0.3 * w).round())),
            ink,
        ));
    }
    if flat {
        glass::rim(out, ctx, face, r, 1.5, &|_| t::HC_COLOR_RIM);
    } else {
        let rim = if offline {
            shade::TINT_CONTROL_RIM_BOTTOM.get()
        } else {
            Color32::WHITE.gamma_multiply(0.2)
        };
        glass::rim(out, ctx, face, r, 1.0, &|_| rim);
    }
    // The stand.
    let neck = Rect::from_min_size(
        pos2(face.center().x - 0.05 * w, face.bottom()),
        vec2(0.1 * w, 0.07 * w),
    );
    out.push(Shape::rect_filled(
        neck,
        CornerRadius::ZERO,
        shade::TINT_TRACK_FILL.get(),
    ));
    let base = Rect::from_min_size(
        pos2(face.center().x - 0.15 * w, neck.bottom()),
        vec2(0.3 * w, (0.028 * w).max(2.0)),
    );
    out.push(Shape::rect_filled(
        base,
        CornerRadius::same(2),
        ON_SURFACE_VARIANT.gamma_multiply(0.5),
    ));
}

/// A word and its icon in a capsule's middle.
fn action_words(
    ui: &Ui,
    out: &mut Vec<Shape>,
    rect: Rect,
    icon: Option<Icon>,
    words: &str,
    ink: Color32,
) {
    const ICON: f32 = 18.0;
    const GAP: f32 = 8.0;
    let room = rect.width() - 2.0 * space::M - icon.map_or(0.0, |_| ICON + GAP);
    let mut job = egui::text::LayoutJob::simple_singleline(
        words.to_owned(),
        semibold(t::TYPE_BODY_SIZE),
        ink,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.painter().layout_job(job);
    let total = icon.map_or(0.0, |_| ICON + GAP) + galley.size().x;
    let mut x = rect.center().x - total / 2.0;
    if let Some(icon) = icon {
        out.extend(icons::shapes(
            icon,
            Rect::from_min_size(pos2(x, rect.center().y - ICON / 2.0), Vec2::splat(ICON)),
            ink,
        ));
        x += ICON + GAP;
    }
    out.push(Shape::galley(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    ));
}

/// How wide a PC's action is: Resume is solid and roomier, Pair has no icon.
pub(super) fn action_width(ui: &Ui, action: PcAction, most: f32) -> f32 {
    let words = ui
        .painter()
        .layout_no_wrap(
            action.words().to_owned(),
            semibold(t::TYPE_BODY_SIZE),
            Color32::WHITE,
        )
        .size()
        .x;
    let wanted = match action {
        PcAction::Resume(_) => 24.0 + 18.0 + 8.0 + words + 24.0,
        PcAction::Pair => 20.0 + words + 20.0,
        _ => 20.0 + 18.0 + 8.0 + words + 20.0,
    };
    wanted.min(most)
}

/// A PC's action. Its halo paints after the page so the next card never cuts it.
pub(super) fn action_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    action: PcAction,
    said: &str,
) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), said));
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, t::FOCUS_SCALE_CONTROL, 1.0);
    let shown = glass::scaled_rect(rect, feel.scale);
    let r = shown.height() / 2.0;
    let solid = matches!(action, PcAction::Resume(_));
    let mut out = Vec::new();
    if solid {
        glass::play(&mut out, &ctx, shown, r);
    } else {
        glass::control(&mut out, &ctx, shown, r);
    }
    lift_shapes(&mut out, &ctx, shown, r, feel.hovered, feel.pressed);
    let ink = match action {
        PcAction::Resume(_) => glass::on_play(),
        // The one PC action in ruby text accent, on a smoked surface: never a second filled Play CTA.
        PcAction::Pair => *ACCENT_TEXT,
        _ => *ON_SURFACE,
    };
    action_words(ui, &mut out, shown, action.icon(), action.words(), ink);
    ui.painter().extend(out);
    if feel.focused {
        let mut ring = Vec::new();
        glass::focus(&mut ring, &ctx, shown, r, solid);
        glass::defer_focused(ui, ring);
    }
    response
}

/// Actionable one-click host update pill on a PC card when the host advertises `Feature::HostUpdate`
/// and an available update: soft ruby tint + rim, download icon, crisp focus ring, and 48 px height.
fn update_host_button(ui: &mut Ui, rect: Rect, id: Id, words: &str, said: &str) -> Response {
    let mut response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), said));
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, t::FOCUS_SCALE_CONTROL, 1.0);
    let shown = glass::scaled_rect(rect, feel.scale);
    let r = shown.height() / 2.0;
    let high = high_contrast();
    let mut out = Vec::new();
    let fill = *crate::theme::MOON_CONTAINER;
    glass::solid(&mut out, &ctx, shown, r, fill);
    lift_shapes(&mut out, &ctx, shown, r, feel.hovered, feel.pressed);
    let rim_color = if high {
        t::HC_COLOR_RIM
    } else {
        *crate::theme::MOON
    };
    let rim_w = if high { 2.0 } else { 1.0 };
    glass::rim(&mut out, &ctx, shown, r, rim_w, &|_| rim_color);
    let ink = *crate::theme::ON_MOON_CONTAINER;
    action_words(ui, &mut out, shown, Some(Icon::Download), words, ink);
    ui.painter().extend(out);
    if feel.focused {
        let mut ring = Vec::new();
        glass::focus(&mut ring, &ctx, shown, r, false);
        glass::defer_focused(ui, ring);
    }
    response = response.on_hover_text(said);
    response
}

fn update_pill_width(ui: &Ui, words: &str, most: f32) -> f32 {
    let text_w = ui
        .painter()
        .layout_no_wrap(
            words.to_owned(),
            semibold(t::TYPE_BODY_SIZE),
            Color32::WHITE,
        )
        .size()
        .x;
    // Match `action_words` horizontal budget (`2 * space::M` + 18 px icon + 8 px gap + rounding slack).
    (2.0 * space::M + 18.0 + 8.0 + text_w + 4.0).min(most)
}

/// The round More at a card's end.
fn more_button(ui: &mut Ui, rect: Rect, id: Id, said: &str) -> Response {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_text(tr("Options"));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), said));
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, t::FOCUS_SCALE_CONTROL, 1.0);
    let shown = glass::scaled_rect(rect, feel.scale);
    let r = shown.height() / 2.0;
    let mut out = Vec::new();
    glass::control(&mut out, &ctx, shown, r);
    lift_shapes(&mut out, &ctx, shown, r, feel.hovered, feel.pressed);
    for step in [-1.0, 0.0, 1.0] {
        out.push(Shape::circle_filled(
            shown.center() + vec2(step * MORE_DOTS_APART, 0.0),
            MORE_DOTS_R,
            *ON_SURFACE,
        ));
    }
    ui.painter().extend(out);
    if feel.focused {
        let mut ring = Vec::new();
        glass::focus(&mut ring, &ctx, shown, r, false);
        glass::defer_focused(ui, ring);
    }
    response
}

/// The dot, or the lock of a PC not paired yet, and the line beside it. True when the line was cut.
fn status_line(ui: &Ui, out: &mut Vec<Shape>, at: Pos2, room: f32, line: &PcLine) -> bool {
    status_words(ui, out, at, room, line, line.words())
}

/// [`status_line`] saying `words`: the line's own, or more after them (where the PC is).
pub(super) fn status_words(
    ui: &Ui,
    out: &mut Vec<Shape>,
    at: Pos2,
    room: f32,
    line: &PcLine,
    words: &str,
) -> bool {
    const FONT: f32 = 15.0;
    let ctx = ui.ctx();
    let ink: Color32 = match line {
        PcLine::Running(_) | PcLine::Online | PcLine::Away(_) => *ON_SURFACE,
        PcLine::Offline | PcLine::NotPaired | PcLine::Checking => *ON_SURFACE_VARIANT,
    };
    let lead = match line {
        PcLine::NotPaired => {
            out.extend(icons::shapes(
                Icon::Lock,
                Rect::from_center_size(pos2(at.x + 7.5, at.y), Vec2::splat(15.0)),
                ink,
            ));
            15.0
        }
        PcLine::Running(_) | PcLine::Online | PcLine::Away(_) => {
            let dot = pos2(at.x + 4.5, at.y);
            if !high_contrast() {
                glass::soft(
                    out,
                    ctx,
                    Rect::from_center_size(dot, Vec2::splat(9.0)),
                    4.5,
                    8.0,
                    shade::COLOR_OK.get(),
                );
            }
            out.push(Shape::circle_filled(dot, 4.5, *OK));
            9.0
        }
        PcLine::Offline | PcLine::Checking => {
            out.push(Shape::circle_filled(
                pos2(at.x + 4.5, at.y),
                4.5,
                shade::COLOR_OFFLINE.get(),
            ));
            9.0
        }
    };
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), regular(FONT), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room - lead - 8.0);
    let galley = ui.painter().layout_job(job);
    let cut = galley.elided;
    out.push(Shape::galley(
        pos2(at.x + lead + 8.0, at.y - galley.size().y / 2.0),
        galley,
        ink,
    ));
    cut
}

impl Launcher {
    pub(super) fn hosts(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        if let Some(state) = first_run_of(view.hosts) {
            self.first_run(ui, view, state, commands);
            return;
        }
        self.found_shown = false;
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            ui.label(
                RichText::new(tr("PCs"))
                    .font(bold(text::LARGE_TITLE))
                    .color(ON_SURFACE),
            );
        });
        ui.add_space(TITLE_GAP - ui.spacing().item_spacing.y);
        let (columns, width) = card_grid(ui.available_width(), CARD_GAP);
        for (row, chunk) in view.hosts.list.chunks(columns).enumerate() {
            let (band, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), PC_CARD_H), Sense::hover());
            for (i, host) in chunk.iter().enumerate() {
                let slot = Rect::from_min_size(
                    band.min + vec2(i as f32 * (width + CARD_GAP), 0.0),
                    vec2(width, PC_CARD_H),
                );
                self.pc_card(ui, view, host, slot, row == 0 && i == 0, commands);
            }
            ui.add_space(CARD_GAP - ui.spacing().item_spacing.y);
        }
        // A short list may not be all of them: say whether the search goes on (or offer it again
        // when it could not start) and where help is.
        if view.hosts.list.len() <= columns {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let words = if view.hosts.discovering {
                    tr("Looking for other PCs on this network")
                } else {
                    tr("Can’t search this network for PCs")
                };
                ui.label(RichText::new(words).color(ON_SURFACE_VARIANT));
                ui.label(RichText::new("·").color(OUTLINE));
                if !view.hosts.discovering {
                    let again = link_button(ui, "Search again");
                    self.focus_item(&again, "pcs-search-again", false);
                    if again.clicked() {
                        commands.push(Command::SearchAgain);
                    }
                    ui.label(RichText::new("·").color(OUTLINE));
                }
                let help = how_to_connect(ui, commands);
                self.focus_item(&help, "how-to-connect", false);
            });
        }
        ui.add_space(space::L);
    }

    fn pc_card(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: &Host,
        slot: Rect,
        first: bool,
        commands: &mut Vec<Command>,
    ) {
        let id = Id::unique(("pc-card", host.id));
        let line = pc_line_of(host);
        let action = pc_action(host);
        let name = host.display_name();
        let ctx = ui.ctx().clone();
        // Clicking the card itself does what it always did; only its action and More take focus.
        let card = ui.interact(slot, id, Sense::CLICK);
        let said = format!("{name}, {}", line.words());
        card.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said.clone()));
        // Over its action the card is still pointed at.
        let hovered = card.contains_pointer() && ui.is_enabled();
        let rise = if spring::motion(&ctx) {
            spring::animate(
                &ctx,
                id.with("rise"),
                if hovered { HOVER_RISE } else { 0.0 },
                spring::FOCUS,
            )
        } else {
            0.0
        };
        let rect = slot.translate(vec2(0.0, -rise));
        let r = t::RADIUS_PANEL;
        // The game on its screen: its cover is asked for although no page of it is open.
        let game = card_game(host, &self.recents);
        if let Some(app) = game {
            request_cover_unseen(ui, view, host.id, app as u32, commands);
        }
        let inner = rect.shrink(PC_CARD_PAD);
        let face = Rect::from_min_size(inner.min, vec2(SCREEN_W, (0.62 * SCREEN_W).round()));
        let stand = 0.07 * SCREEN_W + (0.028 * SCREEN_W).max(2.0);
        let words_left = face.right() + 18.0;
        let words_room = inner.right() - words_left;
        let name_center = face.top() + (face.height() + stand) / 2.0 - 25.0 + 13.0;
        let line_center = name_center + 13.0 + 4.0 + 10.0;
        let mut name_cut = false;
        let mut line_cut = false;
        if ui.is_rect_visible(slot.expand(40.0)) {
            let mut out = Vec::new();
            if rise > 0.01 && !high_contrast() {
                glass::soft(
                    &mut out,
                    &ctx,
                    rect.translate(vec2(0.0, 14.0)),
                    r,
                    34.0,
                    Color32::from_black_alpha(102).gamma_multiply(rise / HOVER_RISE),
                );
            }
            glass::group(&mut out, &ctx, rect, r, group_fill());
            lift_shapes(
                &mut out,
                &ctx,
                rect,
                r,
                hovered,
                card.is_pointer_button_down_on(),
            );
            monitor(ui, &mut out, host, game, face, id.with("art-in"));
            // The name takes two lines before it is cut: the card has room above its action, and
            // two similar names stay apart. The status line moves down by what the second adds.
            let font = bold(t::TYPE_SECTION_SIZE);
            let mut job = egui::text::LayoutJob::simple(
                name.to_owned(),
                font.clone(),
                *ON_SURFACE,
                words_room,
            );
            job.wrap.max_rows = 2;
            let galley = ui.painter().layout_job(job);
            name_cut = galley.elided;
            let one_row = ui
                .painter()
                .layout_no_wrap("A".to_owned(), font, *ON_SURFACE)
                .size()
                .y;
            let extra = (galley.size().y - one_row).max(0.0);
            out.push(Shape::galley(
                pos2(words_left, name_center - one_row / 2.0 - extra / 2.0),
                galley,
                *ON_SURFACE,
            ));
            line_cut = status_line(
                ui,
                &mut out,
                pos2(words_left, line_center + extra / 2.0),
                words_room,
                &line,
            );
            ui.painter().extend(out);
        }
        // Why an offline PC did not answer, with its next step, where the card has no room for it.
        let why = offline_reason(host);
        if name_cut || line_cut || why.is_some() {
            let _ = card.clone().on_hover_text(match why {
                Some(why) => format!("{said}\n{why}"),
                None => said.clone(),
            });
        }
        // A running PC's art comes as any cover does; its list comes first when nothing asked yet.
        if host.reach == Reach::Online && host.paired() && host.running_app().is_some() {
            match running_entry(host) {
                Some(app) => request_cover(ui, view, host.id, app.id as u32, &card, commands),
                None if matches!(host.apps, Apps::NotLoaded) => {
                    commands.push(Command::LoadApps(host.id))
                }
                None => {}
            }
        }
        let foot = pos2(inner.left(), inner.bottom() - ACTION_H);
        let more_rect = Rect::from_min_size(
            pos2(inner.right() - ACTION_H, foot.y),
            Vec2::splat(ACTION_H),
        );
        let update_offer = host.update_offer().map(str::to_owned);
        let avail_buttons = (more_rect.left() - 10.0 - foot.x).max(ACTION_H);
        let update_label = update_offer
            .as_deref()
            .map(|ver| trf("Update to {}", &[&ver]));
        let (action_w, update_rect) = if let Some(words) = update_label.as_deref() {
            let act_w = action_width(ui, action, (avail_buttons * 0.45).max(ACTION_H));
            let ux = foot.x + act_w + 8.0;
            let rem = (more_rect.left() - 8.0 - ux).max(0.0);
            let wanted_pill = update_pill_width(ui, words, rem);
            let pill_rect = (rem >= 88.0)
                .then(|| Rect::from_min_size(pos2(ux, foot.y), vec2(wanted_pill, ACTION_H)));
            if pill_rect.is_some() {
                (act_w, pill_rect)
            } else {
                (action_width(ui, action, avail_buttons), None)
            }
        } else {
            (action_width(ui, action, avail_buttons), None)
        };
        let action_rect = Rect::from_min_size(foot, vec2(action_w, ACTION_H));
        let action_id = Id::unique(("pc-action", host.id));
        let action_response = action_button(
            ui,
            action_rect,
            action_id,
            action,
            &format!("{}, {name}, {}", action.words(), line.words()),
        );
        let update_response = match (
            update_rect,
            update_offer.as_deref(),
            update_label.as_deref(),
        ) {
            (Some(urect), Some(version), Some(words)) => Some(update_host_button(
                ui,
                urect,
                action_id.with("update-host"),
                words,
                &trf("Update the streaming app on {} to {}?", &[&name, &version]),
            )),
            _ => None,
        };
        let more = more_button(
            ui,
            more_rect,
            action_id.with("options"),
            &format!("{}, {name}", tr("Options")),
        );
        // Focus on any footer control brings the whole card into view, clear of the chrome.
        let key = format!("host:{}", host.id);
        let mut whole = action_response.clone();
        whole.rect = slot;
        self.focus_item(&whole, &key, first);
        let update_key = format!("update:{}", host.id);
        if let Some(ref update_btn) = update_response {
            let mut whole_update = update_btn.clone();
            whole_update.rect = slot;
            self.focus_item(&whole_update, &update_key, false);
        }
        let mut whole_more = more.clone();
        whole_more.rect = slot;
        self.focus_item(&whole_more, &format!("options:{}", host.id), false);
        if let Some(ref update_btn) = update_response {
            if update_btn.has_focus() {
                hint_here(ui.ctx(), tr("Update host"));
            }
            if update_btn.clicked()
                && let Some(version) = update_offer
            {
                self.focused_key = Some(update_key);
                self.dialog = Dialog::ConfirmUpdate {
                    host: host.id,
                    name: name.to_owned(),
                    version,
                };
                self.focus_dialog = true;
            }
        }
        if action_response.clicked() {
            commands.push(action.command(host.id));
        } else if card.clicked() {
            host_clicked(host, self.settings.quick_resume, commands);
        }
        let anchor = menu_request(ui, &card, Some(&more))
            .or_else(|| menu_request(ui, &action_response, None));
        if action_response.has_focus() {
            hint_here(ui.ctx(), pc_action(host).words());
        }
        if let Some(anchor) = anchor {
            let beside_card = if matches!(anchor, Anchor::Beside(_)) {
                Anchor::Beside(slot)
            } else {
                anchor
            };
            self.open_menu(Dialog::HostOptions { host: host.id }, beside_card, key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_shows_art_a_little_below_its_middle_and_never_outside_it() {
        // A 3:4 cover on a screen of 1:0.62: the height is what gets cut.
        let uv = face_uv(vec2(300.0, 400.0), vec2(132.0, 82.0));
        assert!(
            uv.left().abs() < 1e-3 && (uv.right() - 1.0).abs() < 1e-3,
            "{uv:?}"
        );
        let spare = 1.0 - uv.height();
        assert!((uv.top() - spare * FACE_ART_Y).abs() < 1e-3, "{uv:?}");
        assert!(uv.bottom() <= 1.0 + 1e-3);
        // Wide art fills the height whatever the place: nothing to shift.
        let wide = face_uv(vec2(1600.0, 400.0), vec2(132.0, 82.0));
        assert!(
            wide.top().abs() < 1e-3 && (wide.bottom() - 1.0).abs() < 1e-3,
            "{wide:?}"
        );
    }

    #[test]
    fn the_disc_stays_inside_the_round_screen() {
        let face = Rect::from_min_size(pos2(10.0, 20.0), vec2(132.0, 82.0));
        let r = 10.0;
        assert_eq!(into_rounded(face, r, face.center()), face.center());
        // Far past the corner it lands on the corner's arc.
        let corner = into_rounded(face, r, face.right_bottom() + vec2(50.0, 50.0));
        let arc_center = face.right_bottom() - Vec2::splat(r);
        assert!(
            ((corner - arc_center).length() - r).abs() < 1e-3,
            "{corner:?}"
        );
        // Past the right edge it lands on the edge.
        let side = into_rounded(face, r, pos2(face.right() + 30.0, face.center().y));
        assert_eq!(side, pos2(face.right(), face.center().y));
    }
}
