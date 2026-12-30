//! The PC's screen in small over the Mouse & keyboard rows: how the mouse, or a finger on an iPhone or
//! iPad, moves things there with the settings below. It shows when a game takes the mouse, what a right
//! drag does in a game that keeps its pointer, and which way a trackpad's scroll is locked. Enter, a
//! controller's button or a remote's OK moves the hand by itself.

use super::*;
use crate::ui::controller_studio::{arrow, pick, play, playing, touch};
use nightjar_policy::touch_modes::{TouchMode, touch_sensitivity};

/// What runs on the PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scene {
    Desktop,
    /// It hides the pointer and turns with the mouse.
    #[default]
    Game,
    /// It keeps the pointer, and turns while the right button is held.
    Pointer,
}

const SCENES: [(Scene, &str, &str); 3] = [
    (Scene::Desktop, en("Desktop"), "pointer-pad-desktop"),
    (Scene::Game, en("Game"), "pointer-pad-game"),
    (
        Scene::Pointer,
        en("Game with a pointer"),
        "pointer-pad-pointer",
    ),
];

/// How long the hand moves by itself, and when it holds the right button in that.
const HAND_SECS: f64 = 3.4;
const HAND_HOLDS: std::ops::Range<f64> = 1.1..2.9;
/// The mark of a scroll's direction stays this long after it.
const SCROLL_SHOWN: f64 = 0.9;
/// How far a full move across the pad turns the view, in its widths.
const TURN: f32 = 1.8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Axis {
    #[default]
    Undecided,
    Vertical,
    Horizontal,
    Free,
}

/// The rule a stream turns a trackpad's scroll by (`desktop-media`'s `ScrollAxisLock`), in notches.
#[derive(Clone, Copy, Debug, Default)]
struct AxisLock {
    axis: Axis,
    across: f32,
    last: f64,
}

impl AxisLock {
    const GAP: f64 = 0.15;
    const DOMINANCE: f32 = 2.0;
    const UNLOCK: f32 = 0.5;

    /// What of a turn at `now` reaches the PC.
    fn turn(&mut self, by: Vec2, now: f64) -> Vec2 {
        if by == Vec2::ZERO {
            return by;
        }
        if now - self.last >= Self::GAP {
            (self.axis, self.across) = (Axis::Undecided, 0.0);
        }
        self.last = now;
        let (x, y) = (by.x.abs(), by.y.abs());
        if self.axis == Axis::Undecided {
            // A mouse wheel's whole notch locks nothing.
            if (x == 0.0 && y.fract() == 0.0) || (y == 0.0 && x.fract() == 0.0) {
                return by;
            }
            self.axis = if y >= Self::DOMINANCE * x {
                Axis::Vertical
            } else if x >= Self::DOMINANCE * y {
                Axis::Horizontal
            } else {
                Axis::Free
            };
        }
        let (along, across, kept) = match self.axis {
            Axis::Vertical => (y, x, vec2(0.0, by.y)),
            Axis::Horizontal => (x, y, vec2(by.x, 0.0)),
            Axis::Undecided | Axis::Free => return by,
        };
        if across >= Self::DOMINANCE * along {
            self.across += across;
            if self.across >= Self::UNLOCK {
                (self.axis, self.across) = (Axis::Free, 0.0);
                return by;
            }
        } else if along >= across {
            self.across = 0.0;
        }
        kept
    }
}

/// Whether the mouse is the game's: it moves by how far the hand moves, with no pointer on this device.
fn captured(s: &Settings, scene: Scene, right_held: bool, tv: bool) -> bool {
    match super::tv::effective_tv_mouse_mode(tv, s.mouse_mode) {
        MouseMode::Capture => true,
        MouseMode::Absolute => false,
        MouseMode::Automatic => match scene {
            Scene::Desktop => false,
            Scene::Game => true,
            Scene::Pointer => {
                right_held
                    && s.right_drag_camera
                    && s.camera_drag_available(cfg!(target_os = "macos"))
            }
        },
    }
}

/// The state the badge names, in the words a stream uses for it.
fn state(s: &Settings, is_captured: bool, tv: bool) -> String {
    let automatic = super::tv::effective_tv_mouse_mode(tv, s.mouse_mode) == MouseMode::Automatic;
    let words = tr(match (automatic, is_captured) {
        (true, true) => en("automatic, captured"),
        (true, false) => en("automatic, desktop pointer"),
        (false, true) => en("Mouse: captured for games"),
        (false, false) => en("Mouse: desktop pointer"),
    });
    if automatic {
        format!("{}: {words}", tr("Mouse mode"))
    } else {
        words.to_owned()
    }
}

#[derive(Clone)]
struct Pad {
    scene: Scene,
    /// The PC's pointer, in fractions of its screen.
    at: Vec2,
    /// Where the game looks, in widths of the screen.
    view: Vec2,
    /// How far the document was scrolled, in notches.
    doc: Vec2,
    lock: AxisLock,
    /// The right button went down here, and where the pointer was then.
    held: Option<(Vec2, Vec2)>,
    /// The hand of the demonstration in the last frame.
    hand: Option<Vec2>,
}

impl Default for Pad {
    fn default() -> Self {
        Self {
            scene: Scene::default(),
            at: vec2(0.42, 0.46),
            view: Vec2::ZERO,
            doc: Vec2::ZERO,
            lock: AxisLock::default(),
            held: None,
            hand: None,
        }
    }
}

fn on_screen(at: Vec2) -> Vec2 {
    vec2(at.x.clamp(0.0, 0.97), at.y.clamp(0.0, 0.94))
}

/// What the hand did since the last frame, in fractions of the pad.
struct Hand {
    /// Where it is, for a pointer that follows it.
    at: Option<Vec2>,
    by: Vec2,
    right: bool,
}

impl Pad {
    fn turn(&mut self, by: Vec2) {
        self.view.x += by.x * TURN;
        self.view.y = (self.view.y + by.y).clamp(-0.6, 0.6);
    }

    /// The mouse over the PC's screen.
    fn mouse(&mut self, s: &Settings, hand: &Hand, dt: f32, tv: bool) -> bool {
        if hand.right && self.held.is_none() {
            self.held = Some((hand.at.unwrap_or(self.at), self.at));
        } else if !hand.right
            && let Some((_, kept)) = self.held.take()
            && self.scene == Scene::Pointer
            && captured(s, self.scene, true, tv)
            && !captured(s, self.scene, false, tv)
        {
            // The pointer is back where the drag began.
            self.at = kept;
            return false;
        }
        let is_captured = captured(s, self.scene, hand.right, tv);
        if is_captured {
            let by = hand.by * s.mouse_speed.clamp(25, 400) as f32 / 100.0;
            match self.scene {
                Scene::Desktop => self.at = on_screen(self.at + by),
                Scene::Game => self.turn(by),
                Scene::Pointer if hand.right => self.turn(by),
                Scene::Pointer => self.at = on_screen(self.at + by),
            }
            return true;
        }
        if let Some(at) = hand.at {
            self.at = on_screen(at);
        }
        match (self.scene, self.held) {
            (Scene::Game, _) => self.turn(hand.by),
            // The game puts its pointer back each picture while the hand's stays away from it: the view
            // spins for as long as the button is held.
            (Scene::Pointer, Some((from, _))) => self.view.x += (self.at.x - from.x) * 6.0 * dt,
            _ => {}
        }
        false
    }

    /// A finger on this device's screen.
    fn finger(&mut self, mode: TouchMode, speed: u32, at: Vec2, by: Vec2) {
        let by = by * touch_sensitivity(speed);
        match mode {
            TouchMode::Direct => self.at = on_screen(at),
            TouchMode::Trackpad | TouchMode::Touchpad | TouchMode::LocalCursor => {
                match self.scene {
                    Scene::Game => self.turn(by),
                    Scene::Desktop | Scene::Pointer => self.at = on_screen(self.at + by),
                }
            }
            TouchMode::MultiTouch | TouchMode::Off => {}
        }
    }
}

/// The hand of the demonstration at `t`: there and back over the pad, with a slight drift.
fn hand_at(t: f64) -> Vec2 {
    let along = (t / HAND_SECS).clamp(0.0, 1.0);
    let x = 0.5 - 0.22 * (along * std::f64::consts::TAU).cos();
    let y = 0.5 - 0.12 * (along * std::f64::consts::TAU).sin();
    vec2(x as f32, y as f32)
}

/// The wheel's turns of this frame in notches, for a pad that has the focus under the pointer. The page
/// stands still meanwhile.
fn wheel(ui: &Ui) -> Vec<Vec2> {
    ui.input_mut(|i| {
        i.smooth_scroll_delta = Vec2::ZERO;
        let shift = i.modifiers.shift;
        i.events
            .iter()
            .filter_map(|event| match event {
                egui::Event::MouseWheel { unit, delta, .. } => {
                    let by = match unit {
                        egui::MouseWheelUnit::Point => *delta / 40.0,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => *delta,
                    };
                    Some(if shift && by.x == 0.0 {
                        vec2(by.y, 0.0)
                    } else {
                        by
                    })
                }
                _ => None,
            })
            .collect()
    })
}

/// The pad over the section's rows, in their card.
pub(super) fn draw(
    ui: &mut Ui,
    s: &Settings,
    rows: &mut Rows<'_>,
    links: &mut Vec<(&'static str, Response)>,
) {
    let (tv, finger) = (rows.tv, rows.ios);
    let id = Id::unique("settings-pointer-pad");
    let mut pad = ui.data(|d| d.get_temp::<Pad>(id)).unwrap_or_default();
    group_row(ui, |ui| {
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        let width = ui.available_width();
        let height = if tv { 72.0 } else { CONTROL_HEIGHT };
        let (at, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let current = SCENES.iter().position(|(scene, ..)| *scene == pad.scene);
        let current = current.unwrap_or_default();
        let words = SCENES.map(|(_, name, _)| tr(name));
        let (picked, responses) = pick(ui, at, id.with("scene"), &words, current);
        if let Some(picked) = picked {
            pad = Pad {
                scene: SCENES[picked].0,
                ..Pad::default()
            };
        }
        if std::mem::take(&mut rows.focus_first) {
            responses[current].request_focus();
        }
        links.extend(SCENES.iter().map(|(.., key)| *key).zip(responses));
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));

        let size = vec2(width, (width * 0.34).clamp(150.0, 220.0));
        let (screen, _) = ui.allocate_exact_size(size, Sense::hover());
        let response = ui.interact(screen, id, Sense::click_and_drag());
        let is_captured = live(ui, s, &mut pad, screen, &response, finger, tv);
        let badge = if finger {
            let mode = tr(super::ios::touch_mode_name(s.touch_mode));
            format!("{}: {mode}", tr("Touch mode"))
        } else {
            state(s, is_captured, tv)
        };
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, badge.as_str()));
        if ui.is_rect_visible(screen) {
            paint(ui, s, &pad, screen, is_captured, finger, &badge);
        }
        focus_ring(
            ui,
            screen,
            &response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        links.push(("pointer-pad", response));
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    });
    ui.data_mut(|d| d.insert_temp(id, pad));
}

/// Moves what the hand moves; whether the mouse is captured now.
fn live(
    ui: &Ui,
    s: &Settings,
    pad: &mut Pad,
    screen: Rect,
    response: &Response,
    finger: bool,
    tv: bool,
) -> bool {
    let play_id = response.id.with("play");
    let by_pointer = ui.input(|i| i.pointer.any_released() || i.pointer.any_down());
    if response.clicked() {
        response.request_focus();
        if !by_pointer {
            play(ui, play_id);
            pad.hand = None;
        }
    }
    let (now, dt) = ui.input(|i| (i.time, i.stable_dt.min(0.1)));
    let still = !spring::motion(ui.ctx());
    if let Some(t) = playing(ui, play_id, HAND_SECS) {
        let at = hand_at(t);
        let by = pad.hand.map_or(Vec2::ZERO, |before| at - before);
        pad.hand = Some(at);
        if finger {
            pad.finger(s.touch_mode, s.mouse_speed, at, by);
            return false;
        }
        if pad.scene == Scene::Desktop && (still || HAND_HOLDS.contains(&t)) {
            // Two fingers down a trackpad, a little sideways too.
            let by = pad.lock.turn(vec2(-0.02, -0.11), now);
            pad.doc += by * dt * 60.0 * 0.4;
        }
        let hand = Hand {
            at: Some(at),
            by,
            right: pad.scene == Scene::Pointer && (still || HAND_HOLDS.contains(&t)),
        };
        return pad.mouse(s, &hand, dt, tv);
    }
    pad.hand = None;
    let over = response.contains_pointer() || response.is_pointer_button_down_on();
    let at = ui
        .input(|i| i.pointer.latest_pos())
        .filter(|_| over)
        .map(|at| (at - screen.min) / screen.size());
    let by = ui.input(|i| i.pointer.delta()) / screen.size();
    if finger {
        if let Some(at) = at.filter(|_| response.is_pointer_button_down_on()) {
            pad.finger(s.touch_mode, s.mouse_speed, at, by);
        }
        return false;
    }
    if at.is_some() {
        // The PC's pointer stands in for this device's.
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        if response.has_focus() {
            for turn in wheel(ui) {
                pad.doc += pad.lock.turn(turn, now);
            }
        }
    }
    if now - pad.lock.last < SCROLL_SHOWN {
        let rest = SCROLL_SHOWN - (now - pad.lock.last);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(rest));
    }
    let right = response.is_pointer_button_down_on()
        && ui.input(|i| i.pointer.button_down(egui::PointerButton::Secondary));
    let hand = Hand {
        at,
        by: if over { by } else { Vec2::ZERO },
        right,
    };
    let is_captured = pad.mouse(s, &hand, dt, tv);
    if right && !is_captured && pad.scene == Scene::Pointer && !still {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    is_captured
}

fn paint(
    ui: &mut Ui,
    s: &Settings,
    pad: &Pad,
    screen: Rect,
    is_captured: bool,
    finger: bool,
    badge: &str,
) {
    let round = egui::CornerRadius::same(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let hairline = Stroke::new(1.0, *OUTLINE_VARIANT);
    ui.painter()
        .rect(screen, round, *NIGHT, hairline, egui::StrokeKind::Inside);
    let clip = screen.shrink(1.0).intersect(ui.clip_rect());
    let painter = ui.painter_at(clip);
    match pad.scene {
        Scene::Desktop => desktop(&painter, screen, pad.doc),
        Scene::Game | Scene::Pointer => {
            let aims = pad.scene == Scene::Game || is_captured;
            game(&painter, screen, pad.view, aims);
            if pad.scene == Scene::Pointer {
                slots(&painter, screen);
            }
        }
    }
    let to = |at: Vec2| screen.min + at * screen.size();
    let holds = pad.held.is_some();
    // The game hides its own pointer, and a captured mouse turns the view without one.
    let hidden = if finger {
        pad.scene == Scene::Game || !moves_a_pointer(s.touch_mode)
    } else {
        is_captured && (pad.scene == Scene::Game || holds)
            || pad.scene == Scene::Game && s.mouse_mode == MouseMode::Automatic
    };
    let mut inside = ui.new_child(UiBuilder::new().max_rect(screen));
    inside.set_clip_rect(clip);
    if !hidden {
        arrow(&inside, to(pad.at), holds);
    }
    let contact = inside
        .ctx()
        .read_response(Id::unique("settings-pointer-pad"))
        .filter(|r| finger && r.is_pointer_button_down_on())
        .and_then(|r| r.interact_pointer_pos())
        .or_else(|| pad.hand.filter(|_| finger).map(to));
    if let Some(contact) = contact {
        touch(&inside, contact);
    }
    let words = ui.painter().layout(
        badge.to_owned(),
        semibold(text::LABEL),
        *ON_SURFACE,
        screen.width()
            - 2.0
                * (crate::theme::plugin_metrics::gap(space::M)
                    + crate::theme::plugin_metrics::gap(space::S)),
    );
    let plate = Rect::from_min_size(
        screen.min
            + vec2(
                crate::theme::plugin_metrics::gap(space::S),
                crate::theme::plugin_metrics::gap(space::S),
            ),
        words.size()
            + vec2(
                2.0 * crate::theme::plugin_metrics::gap(space::S),
                crate::theme::plugin_metrics::gap(space::S),
            ),
    );
    ui.painter().rect(
        plate,
        egui::CornerRadius::same(crate::theme::plugin_metrics::inset_u8(radius::SMALL)),
        *SURFACE_LOWEST,
        hairline,
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        plate.min
            + vec2(
                crate::theme::plugin_metrics::gap(space::S),
                crate::theme::plugin_metrics::gap(space::XS),
            ),
        words,
        *ON_SURFACE,
    );
    if !finger {
        mouse(ui.painter(), screen, holds);
        let now = ui.input(|i| i.time);
        if now - pad.lock.last < SCROLL_SHOWN && pad.lock.last > 0.0 {
            axes(ui.painter(), screen, pad.lock.axis);
        }
    }
}

/// Whether a finger moves the PC's pointer, for the picture to have one.
fn moves_a_pointer(mode: TouchMode) -> bool {
    !matches!(mode, TouchMode::MultiTouch | TouchMode::Off)
}

/// A window with a document over the taskbar.
fn desktop(painter: &egui::Painter, screen: Rect, doc: Vec2) {
    let quiet = *OUTLINE_VARIANT;
    let bar = screen.with_min_y(screen.bottom() - 18.0);
    painter.rect_filled(bar, egui::CornerRadius::ZERO, quiet.gamma_multiply(0.5));
    for n in 0..5 {
        let at = Pos2::new(screen.center().x + (n as f32 - 2.0) * 18.0, bar.center().y);
        let icon = Rect::from_center_size(at, Vec2::splat(9.0));
        painter.rect_filled(icon, egui::CornerRadius::same(2), *OUTLINE);
    }
    let window = Rect::from_min_max(
        screen.min + vec2(screen.width() * 0.16, 44.0),
        Pos2::new(screen.right() - screen.width() * 0.16, bar.top() - 8.0),
    );
    painter.rect(
        window,
        egui::CornerRadius::same(6),
        *SURFACE_LOWEST,
        Stroke::new(1.0, *OUTLINE),
        egui::StrokeKind::Inside,
    );
    let text = painter.with_clip_rect(
        window
            .shrink2(vec2(2.0, 6.0))
            .intersect(painter.clip_rect()),
    );
    const WIDTHS: [f32; 10] = [0.42, 0.86, 0.78, 0.9, 0.5, 0.0, 0.84, 0.72, 0.8, 0.34];
    let step = 13.0;
    // The text goes on for as long as it is scrolled.
    let from = (-doc.y * 3.0 / WIDTHS.len() as f32).floor();
    for n in 0..WIDTHS.len() * 4 {
        let along = WIDTHS[n % WIDTHS.len()];
        if along == 0.0 {
            continue;
        }
        let line = n as f32 + from * WIDTHS.len() as f32;
        let y = window.top() + 12.0 + (line + doc.y * 3.0) * step;
        let x = window.left() + 14.0 + (doc.x * 24.0).clamp(-60.0, 60.0);
        let ink = if n % WIDTHS.len() == 0 {
            *ON_SURFACE_VARIANT
        } else {
            *OUTLINE
        };
        let stroke =
            Rect::from_min_size(Pos2::new(x, y), vec2((window.width() - 28.0) * along, 4.0));
        text.rect_filled(stroke, egui::CornerRadius::same(2), ink);
    }
}

/// A room that goes by as the view turns, with crosshairs where the game aims with the mouse.
fn game(painter: &egui::Painter, screen: Rect, view: Vec2, aims: bool) {
    let line = Stroke::new(1.0, settings_previews::Ink::now().quiet);
    let middle = screen.center();
    let level = middle.y - view.y * screen.height() * 0.5;
    let step = screen.width() / 8.0;
    let shift = (view.x * screen.width()).rem_euclid(step);
    for n in -1..=9 {
        let x = screen.left() + n as f32 * step - shift + step;
        painter.line_segment(
            [Pos2::new(x, screen.top()), Pos2::new(x, screen.bottom())],
            line,
        );
    }
    for n in -3..=3 {
        let y = level + n as f32 * screen.height() / 3.4;
        painter.line_segment(
            [Pos2::new(screen.left(), y), Pos2::new(screen.right(), y)],
            line,
        );
    }
    // Two targets that come round again.
    for (at, size) in [(0.24, 13.0), (0.86, 19.0)] {
        let x = (at - view.x).rem_euclid(1.25) - 0.1;
        let center = Pos2::new(screen.left() + x * screen.width(), level - 4.0);
        let ink = Stroke::new(2.0, *ON_SURFACE_VARIANT);
        painter.circle_stroke(center, size, ink);
        painter.circle_filled(center, 3.0, *ON_SURFACE_VARIANT);
    }
    if aims {
        for dir in [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y] {
            painter.line_segment(
                [middle + dir * 5.0, middle + dir * 13.0],
                Stroke::new(2.0, *ACCENT_TEXT),
            );
        }
        painter.circle_filled(middle, 1.8, *ACCENT_TEXT);
    }
}

/// What a game with a pointer has at its foot.
fn slots(painter: &egui::Painter, screen: Rect) {
    for n in 0..6 {
        let at = Pos2::new(
            screen.center().x + (n as f32 - 2.5) * 27.0,
            screen.bottom() - 20.0,
        );
        painter.rect(
            Rect::from_center_size(at, Vec2::splat(22.0)),
            egui::CornerRadius::same(4),
            *SURFACE_LOWEST,
            Stroke::new(1.0, *OUTLINE),
            egui::StrokeKind::Inside,
        );
    }
}

/// The mouse in the hand, its right button marked while it is held.
fn mouse(painter: &egui::Painter, screen: Rect, holds: bool) {
    let body = Rect::from_min_size(
        screen.left_bottom()
            + vec2(
                crate::theme::plugin_metrics::gap(space::M),
                -crate::theme::plugin_metrics::gap(space::M) - 30.0,
            ),
        vec2(21.0, 30.0),
    );
    let round = egui::CornerRadius::same(10);
    let ink = Stroke::new(1.4, *ON_SURFACE_VARIANT);
    painter.rect_filled(body, round, *SURFACE_LOWEST);
    if holds {
        let button = Rect::from_min_max(body.center_top(), body.right_center() - vec2(0.0, 3.0));
        let round = egui::CornerRadius {
            ne: 10,
            ..egui::CornerRadius::ZERO
        };
        painter.rect_filled(button, round, *ACCENT_TEXT);
    }
    painter.rect_stroke(body, round, ink, egui::StrokeKind::Inside);
    let split = body.center().y - 3.0;
    painter.line_segment([body.center_top(), Pos2::new(body.center().x, split)], ink);
    painter.line_segment(
        [
            Pos2::new(body.left(), split),
            Pos2::new(body.right(), split),
        ],
        ink,
    );
}

/// Both ways a scroll can go, the one it is locked to marked.
fn axes(painter: &egui::Painter, screen: Rect, axis: Axis) {
    const SIDE: f32 = 28.0;
    let from = screen.right_bottom()
        - vec2(
            crate::theme::plugin_metrics::gap(space::M) + 2.0 * SIDE + 6.0,
            crate::theme::plugin_metrics::gap(space::M) + SIDE,
        );
    for (n, (dir, locked)) in [
        (Vec2::X, axis == Axis::Horizontal),
        (Vec2::Y, axis == Axis::Vertical),
    ]
    .into_iter()
    .enumerate()
    {
        let min = from + vec2(n as f32 * (SIDE + 6.0), 0.0);
        let at = Rect::from_min_size(min, Vec2::splat(SIDE));
        let (fill, ink) = if locked {
            (*MOON, *ON_MOON)
        } else {
            (*SURFACE_LOWEST, *ON_SURFACE_VARIANT)
        };
        let rim = Stroke::new(1.0, *OUTLINE);
        let round = egui::CornerRadius::same(crate::theme::plugin_metrics::inset_u8(radius::SMALL));
        painter.rect(at, round, fill, rim, egui::StrokeKind::Inside);
        let line = Stroke::new(1.8, ink);
        let across = vec2(dir.y, dir.x) * 3.5;
        for way in [dir, -dir] {
            let tip = at.center() + way * 8.5;
            painter.line_segment([at.center(), tip], line);
            painter.line_segment([tip, tip - way * 3.5 + across], line);
            painter.line_segment([tip, tip - way * 3.5 - across], line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(mouse_mode: MouseMode, right_drag_camera: bool) -> Settings {
        Settings {
            mouse_mode,
            right_drag_camera,
            raw_mouse: false,
            ..Settings::default()
        }
    }

    #[test]
    fn automatic_captures_a_game_and_a_right_drag_but_never_the_desktop() {
        let s = with(MouseMode::Automatic, true);
        for (scene, held, is) in [
            (Scene::Desktop, false, false),
            (Scene::Desktop, true, false),
            (Scene::Game, false, true),
            (Scene::Pointer, false, false),
            (Scene::Pointer, true, true),
        ] {
            assert_eq!(captured(&s, scene, held, false), is, "{scene:?} {held}");
        }
        let without = with(MouseMode::Automatic, false);
        assert!(!captured(&without, Scene::Pointer, true, false));
        for (mode, is) in [(MouseMode::Capture, true), (MouseMode::Absolute, false)] {
            for (scene, ..) in SCENES {
                assert_eq!(captured(&with(mode, true), scene, false, false), is);
            }
        }
        // A TV has no Automatic: it stays captured there.
        assert!(captured(&s, Scene::Desktop, false, true));
    }

    fn drag(s: &Settings, by: f32) -> Pad {
        let mut pad = Pad {
            scene: Scene::Pointer,
            ..Pad::default()
        };
        let mut at = pad.at;
        for (step, right) in [(0.0, false), (0.0, true), (by, true), (0.0, true)] {
            at.x += step;
            let hand = Hand {
                at: Some(at),
                by: vec2(step, 0.0),
                right,
            };
            pad.mouse(s, &hand, 0.1, false);
        }
        pad
    }

    #[test]
    fn a_captured_right_drag_turns_by_the_hand_and_puts_the_pointer_back() {
        let start = Pad::default().at;
        let on = with(MouseMode::Automatic, true);
        let mut pad = drag(&on, 0.1);
        assert!((pad.view.x - 0.1 * TURN).abs() < 1e-4, "{:?}", pad.view);
        let away = Hand {
            at: Some(vec2(0.52, 0.46)),
            by: Vec2::ZERO,
            right: false,
        };
        pad.mouse(&on, &away, 0.1, false);
        assert_eq!(pad.at, start, "back where the drag began");

        // Without it the view goes on turning while the hand rests, and the pointer went along.
        let pad = drag(&with(MouseMode::Automatic, false), 0.1);
        assert!(
            (pad.view.x - 2.0 * 0.1 * 6.0 * 0.1).abs() < 1e-4,
            "{:?}",
            pad.view
        );
        assert!((pad.at.x - start.x - 0.1).abs() < 1e-4);
    }

    #[test]
    fn a_finger_moves_what_its_touch_mode_says() {
        let moved = |mode, scene| {
            let mut pad = Pad {
                scene,
                ..Pad::default()
            };
            pad.finger(mode, 200, vec2(0.8, 0.2), vec2(0.1, 0.0));
            (pad.at - Pad::default().at, pad.view)
        };
        let (at, _) = moved(TouchMode::Trackpad, Scene::Desktop);
        assert!((at.x - 0.2).abs() < 1e-4, "twice as far at 200%: {at:?}");
        let (at, view) = moved(TouchMode::Trackpad, Scene::Game);
        assert!(at == Vec2::ZERO && view.x > 0.0);
        let (at, _) = moved(TouchMode::Direct, Scene::Desktop);
        assert!((at - (vec2(0.8, 0.2) - Pad::default().at)).length() < 1e-4);
        for mode in [TouchMode::MultiTouch, TouchMode::Off] {
            let still = (Vec2::ZERO, Vec2::ZERO);
            assert_eq!(moved(mode, Scene::Desktop), still, "{mode:?}");
        }
    }

    #[test]
    fn a_scroll_keeps_to_its_axis_until_the_hand_clearly_turns() {
        let mut lock = AxisLock::default();
        assert_eq!(lock.turn(vec2(0.02, 0.2), 1.0), vec2(0.0, 0.2));
        assert_eq!(lock.axis, Axis::Vertical);
        assert_eq!(lock.turn(vec2(0.3, 0.05), 1.05), vec2(0.0, 0.05));
        assert_eq!(lock.turn(vec2(0.3, 0.05), 1.1), vec2(0.3, 0.05), "unlocked");
        // The next gesture decides anew, and a mouse wheel's notch locks nothing.
        assert_eq!(lock.turn(vec2(0.3, 0.05), 2.0), vec2(0.3, 0.0));
        let mut wheel = AxisLock::default();
        assert_eq!(wheel.turn(vec2(0.0, 1.0), 1.0), vec2(0.0, 1.0));
        assert_eq!(wheel.axis, Axis::Undecided);
    }

    #[test]
    fn the_hand_ends_where_it_began() {
        assert!((hand_at(0.0) - hand_at(HAND_SECS)).length() < 1e-4);
        for n in 0..=20 {
            let at = hand_at(HAND_SECS * f64::from(n) / 20.0);
            assert_eq!(on_screen(at), at);
        }
    }
}
