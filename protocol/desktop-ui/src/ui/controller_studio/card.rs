//! The settings card: the controller in the hand, live, with a button for each of its parts around
//! it. A press on a part, or on its button, chooses it; its settings and something to try follow in the
//! same card (`settings::controller_card`). The keyboard, a controller and a remote move between the
//! buttons by where they stand; the picture itself is for a pointer.

use super::input::{Geometry, Reading};
use super::parts::{Chosen, Part, lines, step};
use super::test_mode::{self, Line};
use super::*;
use crate::pads_view::player_line;
use crate::ui::widgets::{Combo, focus_ring, group_row, name_for_readers, paint_lift};
use egui::{FocusDirection, Key, Modifiers, Response};

/// From this inner width the buttons stand around the picture, below it in a grid under it.
const WIDE_FROM: f32 = 600.0;
/// The picture is this many of its units wide, with its air.
const WIDTH: f32 = 186.0;
const DECK_WIDTH: f32 = 212.0;
const MOST_UNIT: f32 = 2.0;
const PICKER_W: f32 = 140.0;
/// The line that names what is pressed.
const STRIP_H: f32 = 18.0;
/// The least a button in the grid is wide.
const GRID_MIN: f32 = 100.0;

pub(in crate::ui) struct Card<'a> {
    pub s: &'a Settings,
    pub style: Style,
    pub pads: &'a PadsView,
    pub layers: &'a crate::controller_layers::MappingLayers,
    pub rumble: &'a std::collections::BTreeMap<String, bool>,
    pub labels: &'a Labels<'a>,
    /// Larger targets for a remote.
    pub tv: bool,
    /// This device can lend its own motion sensor to a controller without one.
    pub device_motion: bool,
    /// What each part is set to, for the controller in the hand.
    pub value: &'a dyn Fn(Part, &Hand<'_>) -> String,
}

/// The controller in the hand, as far as the words on the buttons depend on it.
pub(in crate::ui) struct Hand<'a> {
    pub map: &'a Mapping,
    pub layout: StudioLayout,
    /// The buttons are too narrow for more than a word or two.
    pub brief: bool,
}

impl Hand<'_> {
    /// The kind of controller the PC is told of (`LI_CTYPE_*`), which decides what a game sees where no
    /// model is chosen: the one set for this controller, else its own.
    pub fn arrives_as(&self) -> u8 {
        use crate::gamepad_types::{CTYPE_NINTENDO, CTYPE_PS, CTYPE_XBOX};
        self.map.arrival_type(match self.layout {
            StudioLayout::PlayStation => CTYPE_PS,
            StudioLayout::Nintendo => CTYPE_NINTENDO,
            StudioLayout::Xbox | StudioLayout::SteamDeck => CTYPE_XBOX,
        })
    }
}

/// The controller the card shows, for the preview of the chosen part under it.
pub(in crate::ui) struct Shown {
    pub parts: Vec<(Part, Response)>,
    pub rumble_supported: Option<bool>,
    pub feedback_route: Option<String>,
    pub(super) pad: Option<PadEntry>,
    pub(super) map: Mapping,
    pub(super) layout: StudioLayout,
    pub(super) reading: Reading,
    pub(super) anim_id: Id,
}

impl Shown {
    pub(super) fn pad_key(&self) -> Option<String> {
        self.pad.as_ref().map(|pad| pad.key.clone())
    }

    pub fn hand(&self) -> Hand<'_> {
        Hand {
            map: &self.map,
            layout: self.layout,
            brief: false,
        }
    }
}

/// A button's words, laid out for the width it gets.
struct Callout {
    part: Part,
    name: String,
    value: String,
    rect: Rect,
}

impl Card<'_> {
    pub fn show(self, ui: &mut Ui, chosen: &mut Chosen, test: &mut ControllerTest) -> Shown {
        let mut shown = None;
        group_row(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            shown = Some(self.inside(ui, chosen, test));
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        });
        shown.expect("the card is drawn")
    }

    fn inside(self, ui: &mut Ui, chosen: &mut Chosen, test: &mut ControllerTest) -> Shown {
        let pad = test.shown(self.pads).map(|pad| test.as_read(pad));
        let map = pad.as_ref().map_or_else(Mapping::default, |p| {
            self.layers.resolve(&p.key, self.pads.mappings.get(&p.key))
        });
        let pick_id = layout_id(ui, pad.as_ref());
        let detected = StudioLayout::detect(pad.as_ref(), self.style);
        let width = ui.available_width();
        let wide = width >= WIDE_FROM;
        self.header(ui, width, wide, pad.as_ref(), test, pick_id, detected);
        let layout = ui.data(|d| d.get_temp(pick_id)).unwrap_or(detected);
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));

        let name = pad.as_ref().map(|pad| pad.name.as_str());
        let there: Vec<Part> = Part::ALL
            .into_iter()
            .filter(|part| part.on(layout, name, self.device_motion))
            .collect();
        if !there.contains(&chosen.part) {
            chosen.part = Part::Sticks;
        }
        let settings = PadSettings::from(self.s);
        let hand = Hand {
            map: &map,
            layout,
            brief: !wide,
        };
        let words = |part: Part| (part.label().to_owned(), (self.value)(part, &hand));
        let height = if self.tv { 72.0 } else { 52.0 };
        let (stage, geom, callouts, strip) = if wide {
            around(ui, width, height, layout, &there, words)
        } else {
            below(ui, width, height, layout, &there, words)
        };

        let reading = geom.read(ui, pad.as_ref(), &map, settings, None, None);
        if let Some(control) = reading.active_control {
            let part = Part::of(control);
            if there.contains(&part) {
                chosen.part = part;
            }
            if let ControlTarget::Stick(stick) = control {
                chosen.stick = stick;
            }
        }

        let anim_id = pick_id.with("studio-anim");
        let now = ui.input(|i| i.time);
        let mut anim = ui
            .data(|d| d.get_temp::<StudioAnim>(anim_id))
            .unwrap_or_default();
        if anim.step(now, &reading, spring::motion(ui.ctx())) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        let visible = ui.is_rect_visible(stage);
        if visible {
            // The test goes on while the player can see it.
            test.drawn();
            paint_picture(ui, self.s, layout, &geom, &reading, &anim, pick_id, false);
        }
        ui.data_mut(|d| d.insert_temp(anim_id, anim));

        // The buttons take the press before their lines are drawn, so a new choice shows at once.
        let responses: Vec<Response> = callouts
            .iter()
            .map(|callout| {
                ui.interact(callout.rect, Id::unique(callout.part.key()), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
            })
            .collect();
        for (callout, response) in callouts.iter().zip(&responses) {
            if response.clicked() {
                chosen.part = callout.part;
                crate::ui::feedback_hook::report(
                    ui.ctx(),
                    nightjar_policy::ui_feedback_contract::Event::Confirm,
                );
            }
        }
        walk(ui, &callouts, &responses, wide);
        if visible {
            mark(ui.painter(), &geom, layout, chosen.part);
            if wide {
                for callout in &callouts {
                    let on = callout.part == chosen.part;
                    lead(ui.painter(), callout, layout, &geom, on);
                }
            }
        }
        for (callout, response) in callouts.iter().zip(&responses) {
            paint_callout(ui, callout, response, callout.part == chosen.part, wide);
        }
        if visible {
            self.strip(ui, strip, layout, &reading);
        }
        let supported = pad
            .as_ref()
            .map(|p| self.rumble.get(&p.key).copied().unwrap_or(true));
        let feedback_route = pad
            .as_ref()
            .and_then(|p| self.pads.feedback_routes.get(&p.id).cloned());
        Shown {
            parts: callouts.iter().map(|c| c.part).zip(responses).collect(),
            rumble_supported: supported,
            feedback_route,
            pad,
            map,
            layout,
            reading,
            anim_id,
        }
    }

    /// The controller's name and what to do, with the picture's drop-down and the test beside them or, on
    /// a narrow card, in a line of their own.
    #[allow(clippy::too_many_arguments)]
    fn header(
        &self,
        ui: &mut Ui,
        width: f32,
        wide: bool,
        pad: Option<&PadEntry>,
        test: &mut ControllerTest,
        pick_id: Id,
        detected: StudioLayout,
    ) {
        let height = if self.tv { 72.0 } else { BUTTON_H };
        let gap = crate::theme::plugin_metrics::gap(space::S);
        let test_w = test_mode::button_width(ui).min(width - PICKER_W - gap);
        let words_w = if wide {
            width - PICKER_W - test_w - gap - crate::theme::plugin_metrics::gap(space::L)
        } else {
            width
        };
        let title = pad.map_or_else(
            || self.labels.title.to_owned(),
            |pad| {
                let player = self.s.controllers.then(|| {
                    let one = crate::gamepad_types::one_player(self.s);
                    crate::gamepad_types::sent_index(one, pad.index)
                });
                player_line(player, &pad.name)
            },
        );
        let mut job =
            egui::text::LayoutJob::simple_singleline(title, semibold(text::BODY), *ON_SURFACE);
        job.wrap = egui::text::TextWrapping::truncate_at_width(words_w);
        let title = ui.painter().layout_job(job);
        let line = Line::new(ui, words_w, test, self.pads, self.s.swap_face_buttons);
        let title_h = title.size().y + 2.0;
        let words_h = title_h + line.height;
        let all = if wide {
            words_h.max(height)
        } else {
            words_h + crate::theme::plugin_metrics::gap(space::S) + height
        };
        let (rect, _) = ui.allocate_exact_size(vec2(width, all), Sense::hover());
        let title_at = Rect::from_min_size(rect.min, vec2(words_w, title_h));
        ui.new_child(UiBuilder::new().max_rect(title_at))
            .add(egui::Label::new(title).selectable(false));
        line.show(ui, rect.min + vec2(0.0, title_h), words_w, test);

        let controls = Rect::from_min_size(
            if wide {
                pos2(rect.right() - PICKER_W - gap - test_w, rect.top())
            } else {
                pos2(rect.left(), rect.bottom() - height)
            },
            vec2(PICKER_W + gap + test_w, height),
        );
        let test_at = if wide {
            Rect::from_min_max(
                pos2(controls.right() - test_w, controls.top()),
                controls.max,
            )
        } else {
            Rect::from_min_max(
                pos2(controls.left() + PICKER_W + gap, controls.top()),
                pos2(rect.right(), controls.bottom()),
            )
        };
        let picker = Rect::from_min_size(controls.min, vec2(PICKER_W, height));
        self.picker(ui, picker, pick_id, detected);
        test_mode::button(ui, test_at, test, self.pads);
    }

    fn picker(&self, ui: &mut Ui, at: Rect, pick_id: Id, detected: StudioLayout) {
        let mut layout = ui.data(|d| d.get_temp(pick_id)).unwrap_or(detected);
        let before = layout;
        // As tall as the button beside it.
        let across = egui::Layout::left_to_right(egui::Align::Center).with_cross_justify(true);
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(at).layout(across));
        let response = Combo::from_id_salt("controller-card-layout")
            .selected_text(layout.label())
            .width(at.width())
            .show_ui(ui, |ui| {
                for each in StudioLayout::offered() {
                    ui.selectable_value(&mut layout, each, each.label());
                }
            })
            .response;
        name_for_readers(
            ui,
            &response,
            crate::strings::en("Controller layout"),
            crate::strings::en("Press a control on the picture to change it."),
        );
        if layout != before {
            ui.data_mut(|d| d.insert_temp(pick_id, layout));
        }
    }

    /// Names what is pressed, in room kept for it, so nothing moves when a press comes.
    fn strip(
        &self,
        ui: &Ui,
        (words, value): (Rect, Rect),
        layout: StudioLayout,
        reading: &Reading,
    ) {
        let telemetry = telemetry(self.s, layout, self.labels, reading, None, None);
        if telemetry.live {
            let value_w = paint_value(ui.painter(), value, &telemetry);
            let words = if words == value {
                words.with_max_x(words.right() - value_w)
            } else {
                words
            };
            paint_words(ui.painter(), words, &telemetry);
        }
    }
}

type Placed = (Rect, Geometry, Vec<Callout>, (Rect, Rect));

/// The buttons in three columns with the picture between them.
fn around(
    ui: &mut Ui,
    width: f32,
    height: f32,
    layout: StudioLayout,
    there: &[Part],
    words: impl Fn(Part) -> (String, String),
) -> Placed {
    let deck = layout == StudioLayout::SteamDeck;
    let least: f32 = if height > 60.0 { 160.0 } else { 140.0 };
    // Wider where a language's words need it, at the cost of the picture.
    let side = there
        .iter()
        .filter(|part| part.cell().1 != 1)
        .map(|&part| {
            let (name, value) = words(part);
            callout_width(ui, &name, &value)
        })
        .fold(least, f32::max)
        .min(least + 36.0);
    let air = 22.0;
    let room = width - 2.0 * (side + air);
    let u = (room / if deck { DECK_WIDTH } else { WIDTH }).min(MOST_UNIT);
    let (above, under) = if deck { (45.0, 48.0) } else { (37.0, 45.0) };
    let stage_h = ((above + under) * u + 2.0 * height).round();
    let (stage, _) = ui.allocate_exact_size(vec2(width, stage_h), Sense::hover());
    let center = pos2(stage.center().x, stage.top() + height + above * u);
    let geom = Geometry::card(center, u, layout);
    // The line that names what is pressed runs under the columns.
    let foot = STRIP_H + crate::theme::plugin_metrics::gap(space::XS);
    let gap = ((stage_h - foot - 3.0 * height) / 2.0).clamp(0.0, 26.0);
    let first = (stage_h - 3.0 * height - 2.0 * gap) / 2.0;
    let first = first
        .min(stage_h - foot - 3.0 * height - 2.0 * gap)
        .max(0.0);
    let mut bottom = stage;
    let callouts = there
        .iter()
        .map(|&part| {
            let (name, value) = words(part);
            let (row, column) = part.cell();
            let top = stage.top() + first + row as f32 * (height + gap);
            let rect = match column {
                0 => Rect::from_min_size(pos2(stage.left(), top), vec2(side, height)),
                2 => Rect::from_min_size(pos2(stage.right() - side, top), vec2(side, height)),
                // Between the triggers.
                _ if row == 0 => {
                    let w = callout_width(ui, &name, &value);
                    let w = w.max(side).min(86.0 * u - 14.0);
                    Rect::from_min_size(pos2(center.x - w / 2.0, stage.top()), vec2(w, height))
                }
                _ => {
                    let w = callout_width(ui, &name, &value).clamp(side, side + 80.0);
                    Rect::from_min_size(
                        pos2(center.x - w / 2.0, stage.bottom() - height),
                        vec2(w, height),
                    )
                }
            };
            if (row, column) == (2, 1) {
                bottom = rect;
            }
            Callout {
                part,
                name,
                value,
                rect,
            }
        })
        .collect();
    let line = Rect::from_min_max(pos2(stage.left(), stage.bottom() - STRIP_H), stage.max);
    let strip = (
        line.with_max_x(bottom.left() - crate::theme::plugin_metrics::gap(space::M)),
        line.with_min_x(bottom.right() + crate::theme::plugin_metrics::gap(space::M)),
    );
    (stage, geom, callouts, strip)
}

/// The picture over the whole width and the buttons in lines under it.
fn below(
    ui: &mut Ui,
    width: f32,
    height: f32,
    layout: StudioLayout,
    there: &[Part],
    words: impl Fn(Part) -> (String, String),
) -> Placed {
    let deck = layout == StudioLayout::SteamDeck;
    let u = (width / if deck { DECK_WIDTH } else { WIDTH }).min(MOST_UNIT);
    let (above, under) = if deck { (64.0, 46.0) } else { (55.0, 46.0) };
    let (stage, _) =
        ui.allocate_exact_size(vec2(width, ((above + under) * u).round()), Sense::hover());
    let center = pos2(stage.center().x, stage.top() + above * u);
    let geom = Geometry::card(center, u, layout);
    let (strip, _) = ui.allocate_exact_size(
        vec2(width, STRIP_H + crate::theme::plugin_metrics::gap(space::M)),
        Sense::hover(),
    );
    let strip = Rect::from_min_size(strip.min + vec2(0.0, 5.0), vec2(width, STRIP_H));

    let gap = crate::theme::plugin_metrics::gap(space::S);
    let measure = |words: String, font| {
        let galley = ui.painter().layout_no_wrap(words, font, *ON_SURFACE);
        galley.size().x + 2.0 * crate::theme::plugin_metrics::gap(space::S) + 1.0
    };
    let least = there.iter().fold(GRID_MIN, |most, &part| {
        let (name, value) = words(part);
        most.max(measure(name, semibold(text::LABEL)))
            .max(measure(value, regular(text::CAPTION)))
    });
    let most = (((width + gap) / (least + gap)) as usize).clamp(2, 4);
    let grid = lines(there.len(), most);
    let grid_h = grid.len() as f32 * (height + gap) - gap;
    let (at, _) = ui.allocate_exact_size(vec2(width, grid_h), Sense::hover());
    let mut parts = there.iter();
    let mut callouts = Vec::with_capacity(there.len());
    for (line, count) in grid.into_iter().enumerate() {
        let w = (width - gap * (count - 1) as f32) / count as f32;
        for (n, &part) in parts.by_ref().take(count).enumerate() {
            let min = at.min + vec2(n as f32 * (w + gap), line as f32 * (height + gap));
            let (name, value) = words(part);
            callouts.push(Callout {
                part,
                name,
                value,
                rect: Rect::from_min_size(min, vec2(w, height)),
            });
        }
    }
    (stage, geom, callouts, (strip, strip))
}

const CALLOUT_PAD: f32 = 12.0;

fn callout_width(ui: &Ui, name: &str, value: &str) -> f32 {
    let measure = |words: &str, font| {
        ui.painter()
            .layout_no_wrap(words.to_owned(), font, *ON_SURFACE)
            .size()
            .x
    };
    measure(name, semibold(text::LABEL)).max(measure(value, regular(text::LABEL)))
        + 2.0 * CALLOUT_PAD
        + 1.0
}

/// The arrow keys follow where the buttons stand, never egui's nearest widget: from a button in the
/// left column that would be the drop-down over the picture. Where they lead off the picture egui goes on.
fn walk(ui: &Ui, callouts: &[Callout], responses: &[Response], wide: bool) {
    let Some(at) = responses.iter().position(Response::has_focus) else {
        return;
    };
    let keys = [
        (Key::ArrowRight, 1, 0),
        (Key::ArrowLeft, -1, 0),
        (Key::ArrowDown, 0, 1),
        (Key::ArrowUp, 0, -1),
    ];
    for (key, sideways, down) in keys {
        if !ui.input(|i| i.modifiers.is_none() && i.key_pressed(key)) {
            continue;
        }
        let next = if wide {
            let there: Vec<Part> = callouts.iter().map(|c| c.part).collect();
            step(callouts[at].part, &there, sideways, down)
                .and_then(|part| there.iter().position(|each| *each == part))
        } else {
            in_grid(callouts, at, sideways, down)
        };
        let Some(next) = next else { continue };
        if ui.ctx().input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
            // egui's own move is cancelled.
            ui.memory_mut(|m| {
                m.move_focus(FocusDirection::None);
                m.request_focus(responses[next].id);
            });
            ui.ctx().request_repaint();
        }
        return;
    }
}

/// The button beside `at` in its line, or the nearest in the line above or below.
fn in_grid(callouts: &[Callout], at: usize, sideways: i32, down: i32) -> Option<usize> {
    let from = callouts[at].rect;
    let candidates = callouts.iter().enumerate().filter(|(_, c)| {
        let to = c.rect.center() - from.center();
        if sideways != 0 {
            to.y.abs() < 1.0 && to.x * sideways as f32 > 1.0
        } else {
            to.y * down as f32 > 1.0
        }
    });
    candidates
        .min_by(|(_, a), (_, b)| {
            let far = |c: &Callout| {
                let to = (c.rect.center() - from.center()).abs();
                if sideways != 0 {
                    to.x
                } else {
                    to.y * 100.0 + to.x
                }
            };
            far(a).total_cmp(&far(b))
        })
        .map(|(n, _)| n)
}

/// What a part's button says and does; the chosen one has a strong edge.
fn paint_callout(ui: &Ui, callout: &Callout, response: &Response, on: bool, wide: bool) {
    let said = format!("{}, {}", callout.name, callout.value);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), on, said.as_str())
    });
    if !ui.is_rect_visible(callout.rect) {
        return;
    }
    let ctx = ui.ctx();
    let feel = glass::feel(ctx, response, 1.0, 1.0);
    let rect = callout.rect;
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let mut shapes = Vec::new();
    glass::control(&mut shapes, ctx, rect, r);
    paint_lift(&mut shapes, ctx, rect, r, feel.lift);
    if on {
        glass::rim(&mut shapes, ctx, rect, r, 2.0, &|_| *ON_SURFACE);
    }
    // Words beside the picture start at one edge; over, under and in the grid they stand in the middle.
    let middle = !wide || callout.part.cell().1 == 1;
    let pad = if middle {
        crate::theme::plugin_metrics::gap(space::S)
    } else {
        CALLOUT_PAD
    };
    let line = |words: &str, font, ink| {
        let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 2.0 * pad);
        ui.painter().layout_job(job)
    };
    let value_font = if wide { text::LABEL } else { text::CAPTION };
    let name = line(&callout.name, semibold(text::LABEL), *ON_SURFACE);
    let value = line(&callout.value, regular(value_font), *ON_SURFACE_VARIANT);
    let top = rect.center().y - (name.size().y + value.size().y) / 2.0;
    let x = |galley: &egui::Galley| {
        if middle {
            rect.center().x - galley.size().x / 2.0
        } else {
            rect.left() + pad
        }
    };
    let (name_at, value_at) = (pos2(x(&name), top), pos2(x(&value), top + name.size().y));
    shapes.push(Shape::galley(name_at, name, *ON_SURFACE));
    shapes.push(Shape::galley(value_at, value, *ON_SURFACE_VARIANT));
    ui.painter().extend(shapes);
    focus_ring(
        ui,
        rect,
        response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
}

/// The line from a button to its part, ending in a dot on it.
fn lead(painter: &Painter, callout: &Callout, layout: StudioLayout, geom: &Geometry, on: bool) {
    let end = callout.part.anchor(layout, geom);
    let rect = callout.rect;
    let u = geom.unit;
    let points = match callout.part.cell() {
        (0, 1) if layout == StudioLayout::SteamDeck => {
            // Down the gap between the stick and the screen.
            let p = |x: f32, y: f32| geom.center + vec2(x, y) * u;
            vec![
                pos2(p(-30.0, 0.0).x, rect.bottom()),
                p(-30.0, -40.0),
                p(-47.0, -33.0),
                pos2(p(-47.0, 0.0).x, end.y),
                end,
            ]
        }
        (0, 1) => vec![rect.center_bottom(), end],
        (_, 1) => vec![rect.center_top(), end],
        (_, column) => {
            let toward = if column == 0 { 1.0 } else { -1.0 };
            let start = if column == 0 {
                rect.right_center()
            } else {
                rect.left_center()
            };
            let straight = pos2(start.x + 10.0 * toward, start.y);
            let bend =
                ((end.y - start.y).abs() * 0.6).min(((end.x - straight.x) * toward - 6.0).max(0.0));
            vec![
                start,
                straight,
                pos2(straight.x + bend * toward, end.y),
                end,
            ]
        }
    };
    let ink = if on { *ON_SURFACE } else { *OUTLINE };
    painter.add(Shape::line(
        points,
        Stroke::new(if on { 2.0 } else { 1.0 }, ink),
    ));
    painter.circle_filled(end, if on { 3.5 } else { 2.6 }, ink);
}

/// Rings the chosen part on the picture.
fn mark(painter: &Painter, geom: &Geometry, layout: StudioLayout, part: Part) {
    let u = geom.unit;
    let ring = Stroke::new(2.2, *ON_SURFACE);
    let round = |rect: Rect, r: u8| {
        painter.rect_stroke(
            rect.expand(1.5),
            CornerRadius::same(r),
            ring,
            StrokeKind::Middle,
        );
    };
    let deck = layout == StudioLayout::SteamDeck;
    match part {
        Part::Sticks => {
            for center in geom.sticks {
                painter.circle_stroke(center, 12.5 * u + 1.0, ring);
            }
        }
        Part::Triggers => geom.triggers.iter().for_each(|rect| round(*rect, 5)),
        Part::Touchpad => geom
            .touchpads
            .iter()
            .flatten()
            .for_each(|rect| round(*rect, 5)),
        Part::Buttons => {
            for center in geom.face {
                painter.circle_stroke(center, if deck { 4.7 } else { 6.4 } * u + 1.0, ring);
            }
        }
        Part::Shortcuts => {
            for (n, center) in geom.menu.into_iter().enumerate() {
                let r = match (n, deck) {
                    (1, true) => 4.2,
                    (1, false) => 5.4,
                    _ => 3.1,
                };
                painter.circle_stroke(center, r * u + 1.0, ring);
            }
        }
        // Inside the grips and behind them: the line's dot shows where.
        Part::Paddles | Part::Motion | Part::Vibration => {}
    }
}
