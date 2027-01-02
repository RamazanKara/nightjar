//! Something to try for the parts without a dial: what each face button and paddle sends, a game's
//! rumble as it is sent and as it is felt, the button that lets the gyro through, and what a finger on
//! the touchpad does. Each has one button that plays it, for a keyboard, a controller and a remote;
//! under reduced motion it shows where it ends instead.

use super::card::Shown;
use super::*;
use crate::gamepad_types::BUTTON_NAMES;
use crate::ui::icons::{self, Icon};
use crate::ui::widgets::focus_ring;
use egui::{Color32, CursorIcon, Response};
use nightjar_policy::controller::gyro_button::{GyroButton, GyroGate, GyroSample};
use nightjar_policy::rumble::{RumbleFeel, shape};

/// The links of a preview's own controls, for the page to follow the focus to.
type Links = Vec<(&'static str, Response)>;

const WIDE_FROM: f32 = 560.0;

/// How far a demonstration that a press started has come, in seconds, while it plays. Asks for the
/// frames it needs and for none once it is over. Still under reduced motion: its end, at once.
pub(in crate::ui) fn playing(ui: &Ui, id: Id, secs: f64) -> Option<f64> {
    let start = ui.data(|d| d.get_temp::<f64>(id))?;
    let at = ui.input(|i| i.time) - start;
    if !(0.0..secs).contains(&at) {
        ui.data_mut(|d| d.remove::<f64>(id));
        return None;
    }
    if spring::motion(ui.ctx()) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
        Some(at)
    } else {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(secs - at));
        Some(secs)
    }
}

pub(in crate::ui) fn play(ui: &Ui, id: Id) {
    let now = ui.input(|i| i.time);
    ui.data_mut(|d| d.insert_temp(id, now));
    ui.ctx().request_repaint();
}

/// A dark scene with a hairline round it, as the previews of the picture settings stand on.
fn scene(ui: &Ui, rect: Rect) {
    ui.painter().rect(
        rect,
        CornerRadius::same(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
        *NIGHT,
        Stroke::new(1.0, *OUTLINE_VARIANT),
        StrokeKind::Inside,
    );
}

fn words(ui: &Ui, at: Pos2, align: Align2, words: &str, strong: bool, room: f32) -> Rect {
    let (font, ink) = if strong {
        (semibold(text::LABEL), *ON_SURFACE)
    } else {
        (regular(text::LABEL), *ON_SURFACE_VARIANT)
    };
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(1.0));
    let galley = ui.painter().layout_job(job);
    let rect = align.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, ink);
    rect
}

fn tall(tv: bool) -> f32 {
    if tv { 72.0 } else { BUTTON_H }
}

fn sized(tv: bool) -> Size {
    Size {
        height: tall(tv),
        ..Size::CONTROL
    }
}

/// One button of the controller and the one the game gets for it.
struct Pair {
    from: String,
    to: String,
    down: bool,
}

/// `pairs` in lines of as many as fit: the button in the hand, an arrow, the button in the game.
fn paint_pairs(ui: &mut Ui, pairs: &[Pair], least: f32, id: Id) {
    const LINE_H: f32 = 52.0;
    const ARROW: f32 = 16.0;
    let gap = crate::theme::plugin_metrics::gap(space::S);
    let width = ui.available_width();
    // Both buttons have a column as wide as the widest name, so the arrows stand under each other.
    let widest = |name: fn(&Pair) -> &str| {
        let widths = pairs.iter().map(|pair| glyph_width(ui, name(pair)));
        widths.fold(0.0, f32::max)
    };
    let (from_w, to_w) = (widest(|pair| &pair.from), widest(|pair| &pair.to));
    let least =
        least.max(from_w + ARROW + to_w + 4.0 * crate::theme::plugin_metrics::gap(space::S));
    let fit = ((width + gap) / (least + gap)) as usize;
    // Four in a line, or two and two.
    let per_line = if fit >= pairs.len() { pairs.len() } else { 2 };
    let lines = pairs.len().div_ceil(per_line);
    let height = lines as f32 * (LINE_H + gap) - gap;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let w = (width - gap * (per_line - 1) as f32) / per_line as f32;
    for (n, pair) in pairs.iter().enumerate() {
        let min = rect.min
            + vec2(
                (n % per_line) as f32 * (w + gap),
                (n / per_line) as f32 * (LINE_H + gap),
            );
        let at = Rect::from_min_size(min, vec2(w, LINE_H));
        ui.interact(at, id.with(n), Sense::hover()).widget_info(|| {
            let said = format!("{}, {}: {}", pair.from, tr("Game"), pair.to);
            egui::WidgetInfo::labeled(egui::Role::Label, true, said)
        });
        if !ui.is_rect_visible(at) {
            continue;
        }
        let mut shapes = Vec::new();
        glass::control(
            &mut shapes,
            ui.ctx(),
            at,
            f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
        );
        if pair.down {
            glass::rim(
                &mut shapes,
                ui.ctx(),
                at,
                f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
                2.0,
                &|_| *ACCENT_TEXT,
            );
        }
        ui.painter().extend(shapes);
        let air = ((w - from_w - ARROW - to_w) / 4.0).clamp(4.0, 20.0);
        let room = to_w.min(w - from_w - ARROW - 4.0 * air);
        let mut x = at.center().x - (from_w + ARROW + room) / 2.0 - air;
        let mut place = |wide: f32| {
            let center = pos2(x + wide / 2.0, at.center().y);
            x += wide + air;
            center
        };
        glyph(ui, place(from_w), &pair.from, false, from_w);
        let arrow = Rect::from_center_size(place(ARROW), egui::Vec2::splat(ARROW));
        icons::paint(ui.painter(), Icon::Right, arrow, *ON_SURFACE_VARIANT);
        glyph(ui, place(room), &pair.to, pair.down, room);
    }
}

/// Whether a button's name is short enough to stand in a circle.
fn is_glyph(name: &str) -> bool {
    name.chars().count() <= 2
}

fn glyph_width(ui: &Ui, name: &str) -> f32 {
    if is_glyph(name) {
        return 28.0;
    }
    let galley = ui
        .painter()
        .layout_no_wrap(name.to_owned(), semibold(text::LABEL), *ON_SURFACE);
    galley.size().x.ceil() + 1.0
}

/// A button's glyph in a circle as on the picture, or its name where it has none.
fn glyph(ui: &Ui, at: Pos2, name: &str, lit: bool, room: f32) {
    if !is_glyph(name) {
        words(ui, at, Align2::CENTER_CENTER, name, true, room);
        return;
    }
    let (fill, ink) = if lit {
        (*MOON, *ON_MOON)
    } else {
        (Color32::TRANSPARENT, *ON_SURFACE)
    };
    ui.painter()
        .circle(at, 14.0, fill, Stroke::new(1.3, *OUTLINE));
    ui.painter()
        .text(at, Align2::CENTER_CENTER, name, semibold(text::LABEL), ink);
}

/// The name of the button behind `flag`, as the game's controller has it.
fn sent_name(flag: u32, layout: StudioLayout) -> String {
    match BUTTON_MAP.iter().position(|each| *each == flag) {
        Some(n @ 0..4) => layout.face_labels(false)[n].to_owned(),
        Some(n) => tr(BUTTON_NAMES[n]).to_owned(),
        None => tr("Disabled").to_owned(),
    }
}

/// The four face buttons in the hand and what the game gets for each. `game` is the controller the
/// PC shows it.
pub(in crate::ui) fn buttons(ui: &mut Ui, shown: &Shown, s: &Settings, game: StudioLayout) {
    let from = shown.layout.face_labels(false);
    let pairs: Vec<Pair> = [3, 2, 1, 0]
        .into_iter()
        .map(|n: usize| Pair {
            from: from[n].to_owned(),
            to: sent_name(shown.map.map_buttons(1 << n, s.swap_face_buttons), game),
            down: shown.reading.raw_buttons & (1 << n) != 0,
        })
        .collect();
    paint_pairs(ui, &pairs, 120.0, Id::unique("controller-buttons-preview"));
}

/// What the four paddles send, for their button on the card.
pub(in crate::ui) fn paddle_names(map: &Mapping, game: StudioLayout) -> String {
    let paddles = [17, 16, 19, 18];
    let sent = paddles.map(|n: usize| map.map_buttons(1 << n, false));
    if sent == paddles.map(|n| BUTTON_MAP[n]) {
        return tr("Default").to_owned();
    }
    sent.map(|flag| {
        if BUTTON_MAP[16..20].contains(&flag) || !BUTTON_MAP.contains(&flag) {
            "–".to_owned()
        } else {
            sent_name(flag, game)
        }
    })
    .join(" · ")
}

/// The back of the controller with its paddles, and what each of them sends.
pub(in crate::ui) fn paddles(ui: &mut Ui, shown: &Shown, game: StudioLayout) {
    const BACK_H: f32 = 132.0;
    let deck = shown.layout == StudioLayout::SteamDeck;
    let tags = if deck {
        ["R4", "L4", "R5", "L5"]
    } else {
        ["P1", "P2", "P3", "P4"]
    };
    let down = |n: usize| shown.reading.raw_buttons & (1 << (16 + n)) != 0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BACK_H), Sense::hover());
    if ui.is_rect_visible(rect) {
        let u = (BACK_H / 92.0).min(rect.width() / 210.0);
        let center = rect.center() - vec2(0.0, 5.0 * u);
        let p = |x: f32, y: f32| center + vec2(x, y) * u;
        let fill = if high_contrast() {
            *SURFACE_LOWEST
        } else {
            shade::TINT_SELECTED_FILL.get()
        };
        let rim = Stroke::new(1.5, *OUTLINE);
        if deck {
            let body = Rect::from_center_size(p(0.0, 5.0), vec2(204.0, 80.0) * u);
            ui.painter().rect(
                body,
                CornerRadius::same((18.0 * u) as u8),
                fill,
                rim,
                StrokeKind::Inside,
            );
        } else {
            paint_grips(ui.painter(), p, fill, rim);
        }
        for (n, tag) in tags.into_iter().enumerate() {
            // Right, left, then the same below; the sides as the hands on it see them.
            let side = if n % 2 == 0 { 1.0 } else { -1.0 };
            let x = if deck { 74.0 } else { 58.0 };
            let y = if n < 2 { -10.0 } else { 16.0 };
            let at = Rect::from_center_size(p(side * x, y), vec2(26.0, 18.0) * u);
            let (fill, ink) = if down(n) {
                (*MOON, *ON_MOON)
            } else {
                (*NIGHT, *ON_SURFACE)
            };
            ui.painter().rect(
                at,
                CornerRadius::same(5),
                fill,
                Stroke::new(1.4, *ON_SURFACE_VARIANT),
                StrokeKind::Inside,
            );
            ui.painter().text(
                at.center(),
                Align2::CENTER_CENTER,
                tag,
                semibold(text::LABEL),
                ink,
            );
        }
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::M));
    let pairs: Vec<Pair> = [1, 0, 3, 2]
        .into_iter()
        .map(|n: usize| Pair {
            from: tags[n].to_owned(),
            to: sent_name(shown.map.map_buttons(1 << (16 + n), false), game),
            down: down(n),
        })
        .collect();
    paint_pairs(ui, &pairs, 165.0, Id::unique("controller-paddles-preview"));
}

/// A game's rumble in 32 beats of 60 ms: an engine, two hits, steps and an explosion that fades.
const RUMBLE: [f32; 32] = [
    0.1, 0.05, 0.12, 0.05, 0.0, 0.14, 0.06, 0.0, 0.35, 0.5, 0.3, 0.12, 0.05, 0.0, 0.2, 0.08, 0.2,
    0.08, 0.2, 0.08, 0.0, 1.0, 0.92, 0.78, 0.62, 0.48, 0.36, 0.26, 0.18, 0.12, 0.07, 0.03,
];
const BEAT: f64 = 0.06;

fn felt(level: f32, feel: RumbleFeel) -> f32 {
    f32::from(shape((level * 65535.0).round() as u16, feel)) / 65535.0
}

/// The rumble a game sends beside the one that is felt, and the test. Some(key) asks for the
/// connected controller to vibrate.
pub(in crate::ui) fn vibration(
    ui: &mut Ui,
    shown: &Shown,
    s: &Settings,
    labels: &Labels<'_>,
    tv: bool,
    links: &mut Links,
) -> Option<Option<String>> {
    const BARS_H: f32 = 88.0;
    let feel = s.rumble_feel;
    let id = Id::unique("controller-vibration-preview");
    let width = ui.available_width();
    let at = playing(ui, id, RUMBLE.len() as f64 * BEAT);
    let beat = at
        .filter(|_| spring::motion(ui.ctx()))
        .map(|at| (at / BEAT) as usize);
    let (bars, _) = ui.allocate_exact_size(vec2(width, BARS_H), Sense::hover());
    ui.interact(bars, id.with("bars"), Sense::hover())
        .widget_info(|| {
            let strength = tr(crate::config::rumble_feel_label(feel));
            let said = format!("{}: {strength}", labels.vibration);
            egui::WidgetInfo::labeled(egui::Role::Image, true, said)
        });
    if ui.is_rect_visible(bars) {
        let step = bars.width() / RUMBLE.len() as f32;
        let high = high_contrast();
        for (n, level) in RUMBLE.into_iter().enumerate() {
            let bar = |level: f32| {
                let left = bars.left() + n as f32 * step + 1.0;
                Rect::from_min_max(
                    pos2(left, bars.bottom() - (level * (BARS_H - 4.0)).max(2.0)),
                    pos2(left + step - 3.0, bars.bottom()),
                )
            };
            let round = CornerRadius::same(3);
            let felt = felt(level, feel);
            if felt > 0.0 {
                let ink = if beat == Some(n) {
                    *ON_SURFACE
                } else {
                    *ACCENT_TEXT
                };
                ui.painter().rect_filled(bar(felt), round, ink);
            }
            // The game's own, as an outline over it.
            let ink = if high {
                *ON_SURFACE
            } else {
                *ON_SURFACE_VARIANT
            };
            ui.painter()
                .rect_stroke(bar(level), round, Stroke::new(1.2, ink), StrokeKind::Inside);
        }
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    let height = tall(tv);
    let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let face = Face::new(None, tr("Test"), Tone::Quiet, sized(tv));
    let test = format!("{} · {}", labels.vibration, tr("Test"));
    let button_w = face.width(ui).max(96.0);
    let button_at = row.with_min_x(row.right() - button_w);
    // What each of the two is.
    let mut x = row.left();
    let y = row.center().y;
    for (n, name) in [tr("Game"), labels.vibration].into_iter().enumerate() {
        let swatch = Rect::from_center_size(pos2(x + 6.0, y), egui::Vec2::splat(12.0));
        if n == 0 {
            ui.painter().rect_stroke(
                swatch,
                CornerRadius::same(3),
                Stroke::new(1.2, *ON_SURFACE_VARIANT),
                StrokeKind::Inside,
            );
        } else {
            ui.painter()
                .rect_filled(swatch, CornerRadius::same(3), *ACCENT_TEXT);
        }
        let at = pos2(swatch.right() + 6.0, y);
        let room = button_at.left() - at.x - crate::theme::plugin_metrics::gap(space::S);
        x = words(ui, at, Align2::LEFT_CENTER, name, false, room).right()
            + crate::theme::plugin_metrics::gap(space::L);
    }
    let supported = shown.rumble_supported != Some(false);
    if !supported {
        let room = button_at.left() - x - crate::theme::plugin_metrics::gap(space::S);
        if room > 40.0 {
            words(
                ui,
                pos2(x, y),
                Align2::LEFT_CENTER,
                tr("Not supported"),
                false,
                room,
            );
        }
    }
    let said = if supported {
        test
    } else {
        format!("{} · {}", labels.vibration, tr("Not supported"))
    };
    let on = !feel.is_off();
    let response = button_in(ui, button_at, id.with("test"), face.said(&said), on);
    let clicked = response.clicked();
    links.push(("controller-vibration-test", response));
    if let Some(route) = shown.feedback_route.as_deref() {
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        ui.label(
            egui::RichText::new(route)
                .font(regular(text::LABEL))
                .color(*ON_SURFACE_VARIANT),
        );
    }
    if !clicked {
        return None;
    }
    play(ui, id);
    let now = ui.input(|i| i.time);
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<StudioAnim>(shown.anim_id)
            .trigger_rumble(now);
    });
    (shown.rumble_supported == Some(true)).then(|| shown.pad_key())
}

/// How long the gyro's demonstration takes, when its button goes down in it and when it comes up.
const AIM_SECS: f64 = 3.2;
const AIM_HELD: std::ops::Range<f64> = 0.9..2.9;

/// The buttons and triggers that `button` waits for.
fn gyro_press(button: GyroButton) -> (u32, u8, u8) {
    use nightjar_policy::gamepad_constants::button as pad;
    match button {
        GyroButton::Always => (0, 0, 0),
        GyroButton::HoldL2 => (0, 255, 0),
        GyroButton::HoldR2 => (0, 0, 255),
        GyroButton::HoldL1 => (pad::LB, 0, 0),
        GyroButton::HoldR1 => (pad::RB, 0, 0),
        GyroButton::HoldL3 | GyroButton::SwitchL3 => (pad::LS_CLK, 0, 0),
        GyroButton::HoldR3 | GyroButton::SwitchR3 => (pad::RS_CLK, 0, 0),
    }
}

#[derive(Clone, Default)]
struct Aim {
    gate: GyroGate,
    button: GyroButton,
    /// Where the game looks, in fractions of the scene.
    view: egui::Vec2,
    last: f32,
}

/// The gyro behind its button: the controller tilts, and the game's view follows only while the
/// button lets it.
pub(in crate::ui) fn motion(
    ui: &mut Ui,
    shown: &Shown,
    s: &Settings,
    gyro_name: &str,
    tv: bool,
    links: &mut Links,
) {
    const SCENE_H: f32 = 132.0;
    let id = Id::unique("controller-motion-preview");
    let width = ui.available_width();
    let height = tall(tv);
    let (rect, _) = ui.allocate_exact_size(
        vec2(
            width,
            SCENE_H + crate::theme::plugin_metrics::gap(space::S) + height,
        ),
        Sense::hover(),
    );
    let on = s.controller_motion;
    let button = s.gyro_button;
    let mut aim = ui.data(|d| d.get_temp::<Aim>(id)).unwrap_or_default();
    if aim.button != button {
        (aim.gate, aim.button) = (GyroGate::new(button), button);
    }

    let always = button == GyroButton::Always;
    let label = if always { tr("Test") } else { gyro_name };
    let face = Face::new(None, label, Tone::Quiet, sized(tv));
    let button_w = face.width(ui).min(width);
    let at = Rect::from_min_size(
        pos2(rect.left(), rect.bottom() - height),
        vec2(button_w, height),
    );
    let said = format!("{}, {label}", tr("Motion"));
    let response = button_in(ui, at, id.with("hold"), face.said(&said), on);
    let held = on && response.is_pointer_button_down_on();
    if response.clicked() && on {
        aim = Aim {
            gate: GyroGate::new(button),
            button,
            ..Aim::default()
        };
        play(ui, id.with("play"));
    }
    links.push(("controller-motion-test", response));

    let time = playing(ui, id.with("play"), AIM_SECS);
    let still = !spring::motion(ui.ctx());
    // The controller's own button works as well.
    let report = &shown.reading.report;
    let (buttons, lt, rt) = if held || time.is_some_and(|t| still || AIM_HELD.contains(&t)) {
        gyro_press(button)
    } else {
        (report.buttons, report.lt, report.rt)
    };
    aim.gate.controller(0, 1, buttons, lt, rt);
    let open = on && aim.gate.sample(0, false) == GyroSample::Send;
    let pressed = !always && open && time.is_none();
    let now = ui.input(|i| i.time);
    let tilt = match (time, still) {
        (Some(_), true) => 1.0,
        (Some(t), false) => (t * std::f64::consts::TAU / 1.6).sin() as f32,
        (None, false) if pressed || held => {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
            (now * std::f64::consts::TAU / 1.6).sin() as f32
        }
        (None, true) if pressed || held => 1.0,
        _ => 0.0,
    };
    if open {
        aim.view.x = (aim.view.x + tilt - aim.last).clamp(-1.0, 1.0);
    }
    aim.last = tilt;
    if time.is_none() && !pressed && !held {
        // Over: the view is back in the middle for the next one.
        aim.view = egui::Vec2::ZERO;
        aim.last = 0.0;
    }

    let scenes = rect.with_max_y(rect.top() + SCENE_H);
    if ui.is_rect_visible(scenes) {
        let gap = crate::theme::plugin_metrics::gap(space::M);
        let pad_w = (scenes.width() * 0.36).min(220.0);
        let hand = scenes.with_max_x(scenes.left() + pad_w);
        let view = scenes.with_min_x(hand.right() + gap);
        tilted(ui, hand, tilt, on);
        scene(ui, view);
        let painter = ui.painter_at(view.shrink(1.0));
        let ink = Ink::now();
        // A room that moves as the view turns, under crosshairs that stay.
        let look = aim.view.x * view.width() * 0.2;
        let middle = view.center();
        for n in -6..=6 {
            let x = middle.x + n as f32 * view.width() / 8.0 - look;
            painter.line_segment(
                [pos2(x, view.top()), pos2(x, view.bottom())],
                Stroke::new(1.0, ink.quiet),
            );
        }
        for n in [-1.0_f32, 0.0, 1.0] {
            let y = middle.y + n * view.height() / 3.4;
            painter.line_segment(
                [pos2(view.left(), y), pos2(view.right(), y)],
                Stroke::new(1.0, ink.quiet),
            );
        }
        let target = middle + vec2(view.width() * 0.2 - look, -6.0);
        painter.circle(
            target,
            13.0,
            Color32::TRANSPARENT,
            Stroke::new(2.0, *ON_SURFACE_VARIANT),
        );
        let ink = if open { *ACCENT_TEXT } else { *OUTLINE };
        for dir in [egui::Vec2::X, -egui::Vec2::X, egui::Vec2::Y, -egui::Vec2::Y] {
            painter.line_segment(
                [middle + dir * 5.0, middle + dir * 13.0],
                Stroke::new(2.0, ink),
            );
        }
        painter.circle_filled(middle, 1.8, ink);
        // The room's lines end at the word.
        let plate = painter.add(Shape::Noop);
        let word = words(
            ui,
            view.left_top() + vec2(12.0, 9.0),
            Align2::LEFT_TOP,
            tr("Game"),
            false,
            view.width() - 24.0,
        );
        let around = word.expand2(vec2(5.0, 2.0));
        painter.set(
            plate,
            Shape::rect_filled(around, CornerRadius::same(4), *NIGHT),
        );
    }
    // Whether the gyro gets through now, beside the button.
    let state = if open { tr("On") } else { tr("Off") };
    let from = at.right() + crate::theme::plugin_metrics::gap(space::M);
    if rect.right() - from > 30.0 {
        ui.painter().circle(
            pos2(from + 5.0, at.center().y),
            4.5,
            if open {
                *ACCENT_TEXT
            } else {
                Color32::TRANSPARENT
            },
            Stroke::new(1.4, if open { *ACCENT_TEXT } else { *OUTLINE }),
        );
        words(
            ui,
            pos2(from + 18.0, at.center().y),
            Align2::LEFT_CENTER,
            state,
            open,
            rect.right() - from - 18.0,
        );
    }
    ui.data_mut(|d| d.insert_temp(id, aim));
}

/// A small controller turned by `tilt`.
fn tilted(ui: &Ui, rect: Rect, tilt: f32, on: bool) {
    scene(ui, rect);
    let u = (rect.width() / 220.0).min(rect.height() / 130.0);
    let turn = egui::emath::Rot2::from_angle(tilt * 0.22);
    let center = rect.center() - vec2(0.0, 5.0 * u);
    let p = |x: f32, y: f32| center + turn * (vec2(x, y) * u);
    let ink = if on { *ON_SURFACE } else { *OUTLINE };
    let mut outline: Vec<Pos2> = GRIP_UNIT_POINTS.iter().map(|&(x, y)| p(x, y)).collect();
    outline.extend(GRIP_UNIT_POINTS.iter().rev().map(|&(x, y)| p(-x, y)));
    ui.painter()
        .add(Shape::closed_line(outline, Stroke::new(1.8, ink)));
    for x in [-28.0, 28.0] {
        ui.painter()
            .circle_stroke(p(x, 8.0), 9.0 * u, Stroke::new(1.4, ink));
    }
}

/// A finger's way over the touchpad in the demonstration.
const SWIPE_SECS: f64 = 1.5;

fn swipe(t: f64) -> (f32, f32) {
    let along = (t / SWIPE_SECS).clamp(0.0, 1.0) as f32;
    let eased = along * along * (3.0 - 2.0 * along);
    (0.18 + 0.6 * eased, 0.72 - 0.42 * eased)
}

/// A finger on the controller's touchpad: the PC's pointer, or a touch the game gets.
pub(in crate::ui) fn touchpad(ui: &mut Ui, shown: &Shown, s: &Settings, links: &mut Links) {
    let id = Id::unique("controller-touchpad-preview");
    let mouse = s.gamepad_touchpad_as_mouse;
    let width = ui.available_width();
    let gap = crate::theme::plugin_metrics::gap(space::L);
    let wide = width >= WIDE_FROM;
    let each = if wide { (width - gap) / 2.0 } else { width };
    let height = (each * 0.42).clamp(110.0, 150.0);
    let all = if wide {
        height
    } else {
        2.0 * height + crate::theme::plugin_metrics::gap(space::M)
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, all), Sense::hover());
    let pad = Rect::from_min_size(rect.min, vec2(each, height));
    let screen = Rect::from_min_size(rect.max - vec2(each, height), vec2(each, height));
    let response = ui
        .interact(pad, id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Crosshair);
    let to = if mouse { tr("PC") } else { tr("Game") };
    let does = if mouse { tr("Mouse") } else { tr("Touchpad") };
    response.widget_info(|| {
        let said = format!("{}, {to}: {does}", tr("Touchpad"));
        egui::WidgetInfo::labeled(egui::Role::Button, true, said)
    });
    // Enter, A or OK draws a finger over it.
    if response.clicked() && !ui.input(|i| i.pointer.any_released()) {
        play(ui, id.with("play"));
    }
    let finger = response
        .is_pointer_button_down_on()
        .then(|| response.interact_pointer_pos())
        .flatten()
        .map(|pos| {
            let at = (pos - pad.min) / pad.size();
            (at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0))
        })
        .or_else(|| playing(ui, id.with("play"), SWIPE_SECS).map(swipe));
    // The pointer keeps its place between two strokes, as the PC's does.
    let pointer_id = id.with("pointer");
    let (mut pointer, before) = ui
        .data(|d| d.get_temp::<((f32, f32), Option<(f32, f32)>)>(pointer_id))
        .unwrap_or(((0.4, 0.55), None));
    if let (Some(now), Some(then)) = (finger, before) {
        pointer = (
            (pointer.0 + now.0 - then.0).clamp(0.0, 0.96),
            (pointer.1 + now.1 - then.1).clamp(0.0, 0.92),
        );
    }
    ui.data_mut(|d| d.insert_temp(pointer_id, (pointer, finger)));

    if ui.is_rect_visible(rect) {
        let mut shapes = Vec::new();
        glass::control(
            &mut shapes,
            ui.ctx(),
            pad,
            f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
        );
        ui.painter().extend(shapes);
        ui.painter().rect_stroke(
            pad,
            CornerRadius::same(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
            Stroke::new(1.2, *OUTLINE),
            StrokeKind::Inside,
        );
        scene(ui, screen);
        for (at, name) in [(pad, tr("Touchpad")), (screen, to)] {
            words(
                ui,
                at.left_top() + vec2(12.0, 9.0),
                Align2::LEFT_TOP,
                name,
                false,
                at.width() - 24.0,
            );
        }
        let on = |rect: Rect, at: (f32, f32)| {
            let room = rect.shrink(14.0);
            room.min + vec2(at.0, at.1) * room.size()
        };
        let pressed = shown.reading.down(20);
        if let Some(finger) = finger {
            touch(ui, on(pad, finger));
        }
        if pressed {
            ui.painter().rect_stroke(
                pad.shrink(3.0),
                CornerRadius::same(
                    crate::theme::plugin_metrics::control_u8(radius::CONTROL).saturating_sub(3),
                ),
                Stroke::new(2.0, *ACCENT_TEXT),
                StrokeKind::Inside,
            );
        }
        if mouse {
            arrow(ui, on(screen, pointer), finger.is_some());
        } else if let Some(finger) = finger {
            touch(ui, on(screen, finger));
        }
    }
    focus_ring(
        ui,
        pad,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    links.push(("controller-touchpad-try", response));
}

/// A finger's contact.
pub(in crate::ui) fn touch(ui: &Ui, at: Pos2) {
    let painter = ui.painter();
    if !high_contrast() {
        painter.circle_filled(at, 13.0, ACCENT_TEXT.gamma_multiply(0.25));
    }
    painter.circle_stroke(at, 13.0, Stroke::new(1.4, *ACCENT_TEXT));
    painter.circle_filled(at, 5.0, *ACCENT_TEXT);
}

/// The PC's pointer, its tip at `at`.
pub(in crate::ui) fn arrow(ui: &Ui, at: Pos2, live: bool) {
    let p = |x: f32, y: f32| at + vec2(x, y);
    let head = vec![p(0.0, 0.0), p(0.0, 15.0), p(4.0, 11.6), p(11.0, 11.0)];
    let ink = if live { *ACCENT_TEXT } else { *ON_SURFACE };
    let edge = Stroke::new(1.0, *NIGHT);
    ui.painter().add(Shape::convex_polygon(
        vec![p(4.0, 11.0), p(6.4, 10.4), p(9.4, 17.0), p(7.0, 18.0)],
        ink,
        edge,
    ));
    ui.painter().add(Shape::convex_polygon(head, ink, edge));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swipe_starts_and_ends_on_the_touchpad() {
        for n in 0..=10 {
            let (x, y) = swipe(SWIPE_SECS * f64::from(n) / 10.0);
            assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y));
        }
        assert!(swipe(SWIPE_SECS).0 > swipe(0.0).0);
    }

    #[test]
    fn the_felt_rumble_is_the_one_a_stream_plays() {
        for level in RUMBLE {
            assert_eq!(felt(level, RumbleFeel::Off), 0.0);
            assert!((felt(level, RumbleFeel::Standard) - level).abs() < 0.001);
            assert!(felt(level, RumbleFeel::Subtle) <= level + 0.001);
            assert!(felt(level, RumbleFeel::Strong) + 0.001 >= level);
        }
    }

    #[test]
    fn every_gyro_button_has_the_press_that_opens_it() {
        for button in GyroButton::ALL {
            let mut gate = GyroGate::new(button);
            let before = gate.sample(0, false) == GyroSample::Send;
            assert_eq!(before, button == GyroButton::Always, "{button:?}");
            let (buttons, lt, rt) = gyro_press(button);
            gate.controller(0, 1, buttons, lt, rt);
            assert_eq!(gate.sample(0, false), GyroSample::Send, "{button:?}");
        }
    }

    #[test]
    fn a_button_is_named_as_the_games_controller_has_it() {
        assert_eq!(sent_name(BUTTON_MAP[0], StudioLayout::Xbox), "A");
        assert_eq!(sent_name(BUTTON_MAP[0], StudioLayout::PlayStation), "×");
        assert_eq!(
            sent_name(BUTTON_MAP[9], StudioLayout::Xbox),
            "Left shoulder"
        );
        assert_eq!(sent_name(0, StudioLayout::Xbox), "Disabled");
    }

    #[test]
    fn the_paddles_button_names_what_they_send_once_one_is_mapped() {
        let mut map = Mapping::default();
        assert_eq!(paddle_names(&map, StudioLayout::Xbox), "Default");
        // Left before right, as they lie under the fingers.
        map.buttons[17] = Some(BUTTON_MAP[0]);
        assert_eq!(paddle_names(&map, StudioLayout::Xbox), "A · – · – · –");
        map.buttons = map.buttons.map(|_| Some(0));
        assert_eq!(paddle_names(&map, StudioLayout::Xbox), "– · – · – · –");
    }

    #[test]
    fn nintendo_buttons_say_what_is_printed_on_them_once_swapped() {
        let map = Mapping::default();
        let game = |n: usize, swap| sent_name(map.map_buttons(1 << n, swap), StudioLayout::Xbox);
        // South is B on a Switch controller.
        let printed = StudioLayout::Nintendo.face_labels(false);
        for (n, printed) in printed.into_iter().enumerate() {
            assert_ne!(game(n, false), printed);
            assert_eq!(game(n, true), printed);
        }
    }
}
