//! What a tap and a hold of Start, Guide and Back do with the settings as they are, one line for each:
//! the time runs along it while the button is held here or on the controller, and what comes of it lights
//! up. Enter, A or OK plays the hold.

use super::card::Shown;
use super::feel::{play, playing};
use super::*;
use crate::strings::en;
use crate::ui::icons::{self, Icon};
use egui::Response;
use nightjar_policy::choices::BackButton;
use nightjar_policy::controller::state_machine::START_DOWN_TIME_MOUSE_MODE_MS;
use nightjar_policy::radial_wheel::{HOLD_DELAY_MS, HoldButton, suppresses_guide_menu_hold};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Start,
    Guide,
    Back,
}

/// Where a press goes, or what it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Game,
    Pc,
    ControlCenter,
    Guide,
    Wheel,
    MouseMode,
}

impl Does {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Game => en("Game"),
            Self::Pc => en("PC"),
            Self::ControlCenter => en("Control Center"),
            Self::Guide => en("Guide"),
            Self::Wheel => en("Radial wheel"),
            Self::MouseMode => en("Mouse mode"),
        })
    }

    const fn icon(self) -> Option<Icon> {
        match self {
            Self::ControlCenter => Some(Icon::Sliders),
            Self::Wheel => Some(Icon::Grid),
            Self::MouseMode => Some(Icon::Mouse),
            Self::Game | Self::Pc | Self::Guide => None,
        }
    }
}

/// What a tap of a button does, and a hold with the milliseconds it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lane {
    tap: Does,
    hold: Option<(Does, u32)>,
}

impl Key {
    const ALL: [Self; 3] = [Self::Start, Self::Guide, Self::Back];

    /// SDL's index of the button.
    const fn button(self) -> usize {
        match self {
            Self::Back => 4,
            Self::Guide => 5,
            Self::Start => 6,
        }
    }

    /// The button's name on this controller.
    fn label(self, layout: StudioLayout) -> &'static str {
        let style = match layout {
            StudioLayout::PlayStation => Style::PlayStation,
            StudioLayout::Nintendo => Style::Nintendo,
            StudioLayout::Xbox | StudioLayout::SteamDeck => Style::Xbox,
        };
        match self {
            Self::Start => style.start(),
            Self::Guide => style.guide(),
            Self::Back => style.select(),
        }
    }

    const fn link(self) -> &'static str {
        match self {
            Self::Start => "controller-hold-start",
            Self::Guide => "controller-hold-guide",
            Self::Back => "controller-hold-back",
        }
    }

    fn lane(self, s: &Settings) -> Lane {
        let wheel = s
            .gamepad_radial_wheel
            .then_some(s.gamepad_radial_wheel_button);
        let wheel_hold = Some((Does::Wheel, HOLD_DELAY_MS as u32));
        match self {
            Self::Start => Lane {
                tap: Does::Game,
                hold: if wheel == Some(HoldButton::Start) {
                    wheel_hold
                } else {
                    let ms = START_DOWN_TIME_MOUSE_MODE_MS as u32;
                    s.controller_mouse.then_some((Does::MouseMode, ms))
                },
            },
            Self::Guide => Lane {
                tap: Does::Pc,
                hold: if suppresses_guide_menu_hold(
                    s.gamepad_radial_wheel,
                    s.gamepad_radial_wheel_button,
                ) {
                    wheel_hold
                } else {
                    (s.guide_hold_ms > 0).then_some((Does::ControlCenter, s.guide_hold_ms))
                },
            },
            Self::Back => Lane {
                tap: match BackButton::from_saved(s.back_opens_menu, s.back_as_guide) {
                    BackButton::Back => Does::Game,
                    BackButton::StreamMenu => Does::ControlCenter,
                    BackButton::Guide => Does::Guide,
                },
                hold: None,
            },
        }
    }
}

/// How long a hold is shown past the moment it counts, and a tap.
const AFTER: f64 = 0.9;
const TAP: f64 = 0.6;

/// Since when a button is down, and what its last press came to.
#[derive(Clone, Copy, Default)]
struct Press {
    since: Option<f64>,
    result: Option<(Does, f64)>,
}

pub(in crate::ui) fn holds(
    ui: &mut Ui,
    shown: &Shown,
    s: &Settings,
    tv: bool,
    links: &mut Vec<(&'static str, Response)>,
) {
    let height = if tv { 72.0 } else { BUTTON_H };
    let gap = crate::theme::plugin_metrics::gap(space::S);
    let size = Size {
        height,
        pad: 14.0,
        ..Size::CONTROL
    };
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), 3.0 * height + 2.0 * gap),
        Sense::hover(),
    );
    let name_w = Key::ALL
        .map(|key| Face::new(None, key.label(shown.layout), Tone::Quiet, size).width(ui))
        .into_iter()
        .fold(84.0, f32::max);
    for (n, key) in Key::ALL.into_iter().enumerate() {
        let line = Rect::from_min_size(
            rect.min + vec2(0.0, n as f32 * (height + gap)),
            vec2(rect.width(), height),
        );
        let lane = key.lane(s);
        let id = Id::unique(key.link());
        let name = key.label(shown.layout);
        let said = match lane.hold {
            Some((does, ms)) => format!(
                "{name}: {}. {}: {}",
                lane.tap.label(),
                crate::ui::settings::guide_hold_name(ms),
                does.label()
            ),
            None => format!("{name}: {}", lane.tap.label()),
        };
        let button = line.with_max_x(line.left() + name_w);
        let face = Face::new(None, name, Tone::Quiet, size).said(&said);
        let response = button_in(ui, button, id, face, true);
        let track = line.with_min_x(button.right() + crate::theme::plugin_metrics::gap(space::M));
        let (held, result) = press(ui, id, &response, key, lane, shown);
        if ui.is_rect_visible(line) {
            paint_lane(ui, track, lane, held, result);
        }
        links.push((key.link(), response));
    }
}

/// How long the button has been down, by the pointer, on the controller or in the demonstration, and
/// what the press came to.
fn press(
    ui: &Ui,
    id: Id,
    response: &Response,
    key: Key,
    lane: Lane,
    shown: &Shown,
) -> (Option<f64>, Option<Does>) {
    let now = ui.input(|i| i.time);
    let by_pointer = response.is_pointer_button_down_on();
    let on_pad = shown.reading.raw_buttons & (1 << key.button()) != 0;
    let mut press = ui.data(|d| d.get_temp::<Press>(id)).unwrap_or_default();
    let needs = lane.hold.map_or(0.0, |(_, ms)| f64::from(ms) / 1000.0);
    let comes_to = |held: f64| match lane.hold {
        Some((does, _)) if held >= needs => does,
        _ => lane.tap,
    };
    let play_id = id.with("play");
    // A keyboard, a controller and a remote have no hold here: they get to see it.
    if response.clicked() && !ui.input(|i| i.pointer.any_released()) {
        play(ui, play_id);
        press = Press::default();
    }
    let demo = playing(
        ui,
        play_id,
        if lane.hold.is_some() {
            needs + AFTER
        } else {
            TAP
        },
    );
    let held = if by_pointer || on_pad {
        let since = *press.since.get_or_insert(now);
        press.result = None;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
        Some(now - since)
    } else {
        if let Some(since) = press.since.take() {
            press.result = Some((comes_to(now - since), now));
        }
        demo
    };
    let result = match (held, press.result) {
        // A hold counts while the button is still down; a tap once it is let go.
        (Some(held), _) if lane.hold.is_some() && held >= needs => Some(comes_to(held)),
        (Some(_), _) if demo.is_some() && lane.hold.is_none() => Some(lane.tap),
        (Some(_), _) => None,
        (None, Some((does, at))) if now - at < TAP => {
            let left = std::time::Duration::from_secs_f64(TAP - (now - at));
            ui.ctx().request_repaint_after(left);
            Some(does)
        }
        (None, _) => {
            press.result = None;
            None
        }
    };
    ui.data_mut(|d| d.insert_temp(id, press));
    (held, result)
}

fn paint_lane(ui: &Ui, track: Rect, lane: Lane, held: Option<f64>, result: Option<Does>) {
    const PAD: f32 = 12.0;
    let ctx = ui.ctx();
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let mut shapes = Vec::new();
    glass::control(&mut shapes, ctx, track, r);
    ui.painter().extend(shapes);
    let layout = |words: &str, strong: bool, room: f32| {
        // Smaller, then on two lines, before a word is cut.
        let mut tries = [(text::LABEL, 1), (text::CAPTION, 1), (text::LABEL, 2)]
            .into_iter()
            .map(|(size, rows)| {
                let (font, ink) = if strong {
                    (semibold(size), *ON_SURFACE)
                } else {
                    (regular(size), *ON_SURFACE_VARIANT)
                };
                let room = room.max(1.0);
                let mut job = egui::text::LayoutJob::simple(words.to_owned(), font, ink, room);
                job.wrap.max_rows = rows;
                ui.painter().layout_job(job)
            });
        let first = tries.next().expect("a size");
        if first.elided {
            tries.find(|galley| !galley.elided).unwrap_or(first)
        } else {
            first
        }
    };
    let tapped = result == Some(lane.tap) && lane.hold.is_none_or(|(does, _)| does != lane.tap);
    let tap = layout(lane.tap.label(), tapped, track.width() - 2.0 * PAD);
    let tap_w = tap.size().x + 2.0 * PAD;
    // Where the hold starts to count: to scale where the words leave the room.
    let hold = lane.hold.map(|(does, ms)| {
        let fired = result == Some(does);
        let time = crate::ui::settings::guide_hold_name(ms);
        let icon = if does.icon().is_some() {
            16.0 + 8.0
        } else {
            0.0
        };
        let room = track.width() - tap_w - 2.0 * PAD - icon;
        let time = layout(&time, false, room);
        let words = layout(does.label(), true, room - time.size().x - 8.0);
        let width = icon + words.size().x + 8.0 + time.size().x + 2.0 * PAD;
        let to_scale = track.width() * (ms as f32 / 1700.0).min(0.7);
        let x = track.left() + to_scale.clamp(tap_w, (track.width() - width).max(tap_w));
        (x, ms, does, words, time, fired)
    });
    let edge = hold.as_ref().map_or(track.right(), |hold| hold.0);
    let painter = ui.painter();
    // Rounded where the track is, straight at the mark between a tap and a hold.
    let corner = crate::theme::plugin_metrics::control_u8(radius::CONTROL);
    let left_part = |to: f32| {
        let round_right = to >= track.right() - f32::from(corner);
        (
            track.with_max_x(to),
            CornerRadius {
                nw: corner,
                sw: corner,
                ne: if round_right { corner } else { 0 },
                se: if round_right { corner } else { 0 },
            },
        )
    };
    let right_corners = CornerRadius {
        ne: corner,
        se: corner,
        nw: 0,
        sw: 0,
    };
    let high = high_contrast();
    let lit = if high {
        egui::Color32::TRANSPARENT
    } else {
        MOON.gamma_multiply(0.32)
    };
    if hold.is_some() && !high {
        painter.rect_filled(
            track.with_min_x(edge),
            right_corners,
            shade::TINT_SELECTED_FILL.get(),
        );
    }
    if let Some(held) = held.filter(|_| lane.hold.is_some()) {
        let needs = lane.hold.map_or(1.0, |(_, ms)| f64::from(ms) / 1000.0);
        let x = if held < needs {
            egui::lerp(track.left()..=edge, (held / needs) as f32)
        } else {
            let over = ((held - needs) / AFTER).min(1.0) as f32;
            egui::lerp(edge..=track.right(), over)
        };
        let x = x.max(track.left() + f32::from(corner));
        let (done, corners) = left_part(x);
        painter.rect_filled(done, corners, lit);
        painter.line_segment(
            [pos2(x, track.top() + 3.0), pos2(x, track.bottom() - 3.0)],
            Stroke::new(2.0, *ACCENT_TEXT),
        );
    }
    let mark = Stroke::new(2.0, *ACCENT_TEXT);
    if tapped {
        let (part, corners) = left_part(edge);
        painter.rect(part, corners, lit, mark, StrokeKind::Inside);
    }
    let y = track.center().y;
    painter.galley(
        pos2(track.left() + PAD, y - tap.size().y / 2.0),
        tap,
        *ON_SURFACE,
    );
    let Some((x, _, does, words, time, fired)) = hold else {
        return;
    };
    if fired {
        let part = track.with_min_x(x);
        painter.rect(part, right_corners, lit, mark, StrokeKind::Inside);
    }
    painter.line_segment(
        [pos2(x, track.top()), pos2(x, track.bottom())],
        Stroke::new(2.0, *ON_SURFACE),
    );
    let mut at = x + PAD;
    if let Some(icon) = does.icon() {
        let slot = Rect::from_center_size(pos2(at + 8.0, y), egui::Vec2::splat(16.0));
        icons::paint(painter, icon, slot, *ON_SURFACE);
        at += 24.0;
    }
    for galley in [words, time] {
        let size = galley.size();
        painter.galley(pos2(at, y - size.y / 2.0), galley, *ON_SURFACE);
        at += size.x + 8.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way the settings can share the three buttons.
    #[test]
    fn a_tap_and_a_hold_do_what_the_settings_say() {
        let mut seen = 0;
        for wheel in [false, true] {
            for wheel_button in HoldButton::ALL {
                for mouse in [false, true] {
                    for guide_hold_ms in crate::config::GUIDE_HOLD_MS {
                        for back in BackButton::ALL {
                            let mut s = Settings {
                                gamepad_radial_wheel: wheel,
                                gamepad_radial_wheel_button: wheel_button,
                                controller_mouse: mouse,
                                guide_hold_ms,
                                ..Settings::default()
                            };
                            (s.back_opens_menu, s.back_as_guide) = back.to_saved();
                            let lanes = Key::ALL.map(|key| key.lane(&s));
                            let wheels = lanes
                                .iter()
                                .filter(|lane| lane.hold == Some((Does::Wheel, 400)))
                                .count();
                            assert_eq!(wheels, usize::from(wheel), "one button opens it");
                            let start = lanes[0].hold;
                            if wheel && wheel_button == HoldButton::Start {
                                assert_eq!(start, Some((Does::Wheel, 400)));
                            } else {
                                assert_eq!(start, mouse.then_some((Does::MouseMode, 750)));
                            }
                            if !(wheel && wheel_button == HoldButton::Guide) {
                                let menu = (Does::ControlCenter, guide_hold_ms);
                                assert_eq!(lanes[1].hold, (guide_hold_ms > 0).then_some(menu));
                            }
                            assert_eq!((lanes[0].tap, lanes[1].tap), (Does::Game, Does::Pc));
                            assert_eq!(lanes[2].hold, None);
                            assert_eq!(
                                lanes[2].tap,
                                match back {
                                    BackButton::Back => Does::Game,
                                    BackButton::StreamMenu => Does::ControlCenter,
                                    BackButton::Guide => Does::Guide,
                                }
                            );
                            seen += 1;
                        }
                    }
                }
            }
        }
        assert!(seen >= 48, "{seen} combinations");
    }
}
