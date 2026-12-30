//! A choice along one line, from the least delay on the left to the most even motion on the right:
//! Stream smoothness and Frame pacing. Each stop is a target of its own that a pointer, the keyboard, a
//! controller and a remote reach alike. Where a language's words have no room under their stops the line
//! stands upright, one stop a row.

use super::*;
use crate::ui::widgets::longest_word;
use std::sync::Arc;

const SIDE: f32 = 6.0;
const KNOB: f32 = 9.0;
const DOT: f32 = 5.0;
/// From the top of a stop to the line.
const LINE_Y: f32 = 20.0;
/// From the line to the words under it.
const WORDS_Y: f32 = 16.0;
/// The words under a stop take no more lines than this.
const LINES: usize = 3;
/// An upright line's stops, from the left edge to their words.
const UPRIGHT_WORDS_X: f32 = 38.0;
/// A row as wide as this keeps its Reset beside the line.
const WIDE_FROM: f32 = 520.0;

pub(super) struct Stops<'a> {
    pub id: &'static str,
    /// The setting's name, for a screen reader.
    pub name: &'a str,
    pub labels: &'a [&'a str],
    /// None while the settings match no stop.
    pub current: Option<usize>,
    /// The first choice decides by itself, so it stands beside the line instead of on it.
    pub auto_first: bool,
    /// Larger targets for a remote.
    pub tv: bool,
}

/// A line for the row about to be drawn: its [`Stops::id`] and how many stops it has.
#[derive(Clone, Copy)]
pub(super) struct Line {
    pub id: &'static str,
    pub stops: usize,
}

impl Line {
    /// The first and the last stop of the line just drawn, where it stands upright.
    pub(super) fn upright(self, ui: &Ui) -> Option<[Id; 2]> {
        let ends = [0, self.stops - 1].map(|n| stop_id(self.id, n));
        let [first, last] = ends.map(|id| super::rows::focus_rect(ui, id));
        (last?.top() > first?.top()).then_some(ends)
    }
}

fn stop_id(line: &str, n: usize) -> Id {
    Id::unique((line, n))
}

fn centered(ui: &Ui, words: &str, font: egui::FontId, room: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(words.to_owned(), font, Color32::PLACEHOLDER, room);
    job.halign = Align::Center;
    ui.painter().layout_job(job)
}

/// `width` shared out evenly, but for a stop that needs more than its share; None where that is too
/// much together.
fn columns(needs: &[f32], width: f32) -> Option<Vec<f32>> {
    if needs.iter().sum::<f32>() > width {
        return None;
    }
    let mut wide = vec![false; needs.len()];
    loop {
        let taken: f32 = needs
            .iter()
            .zip(&wide)
            .filter(|(_, w)| **w)
            .map(|(n, _)| n)
            .sum();
        let others = wide.iter().filter(|w| !**w).count();
        let share = (width - taken) / others.max(1) as f32;
        let mut more = false;
        for (need, wide) in needs.iter().zip(&mut wide) {
            if !*wide && *need > share {
                (*wide, more) = (true, true);
            }
        }
        if !more {
            let column = |(need, wide): (&f32, &bool)| if *wide { *need } else { share };
            return Some(needs.iter().zip(&wide).map(column).collect());
        }
    }
}

type Under = (Vec<f32>, Vec<Arc<egui::Galley>>);

/// The stops' columns and the words under them, in the larger size that fits; None where neither does.
fn under(ui: &Ui, labels: &[&str], width: f32) -> Option<Under> {
    [text::LABEL, text::CAPTION].into_iter().find_map(|size| {
        let font = semibold(size);
        let needs: Vec<f32> = labels
            .iter()
            .map(|l| {
                (longest_word(ui, l, &font) + 2.0 * SIDE)
                    .ceil()
                    .max(CONTROL_HEIGHT)
            })
            .collect();
        let columns = columns(&needs, width)?;
        let galleys: Vec<_> = labels
            .iter()
            .zip(&columns)
            .map(|(l, column)| centered(ui, l, font.clone(), column - 2.0 * SIDE))
            .collect();
        galleys
            .iter()
            .all(|g| g.rows.len() <= LINES)
            .then_some((columns, galleys))
    })
}

impl Stops<'_> {
    /// The stop picked this frame, and the row's control: the current stop, or the first, with the room
    /// the whole line takes.
    pub(super) fn show(&self, ui: &mut Ui) -> (Option<usize>, Response) {
        let count = self.labels.len();
        let width = self.width(ui);
        let words = under(ui, self.labels, width);
        let least = if self.tv { 72.0 } else { CONTROL_HEIGHT };
        let (height, slots): (f32, Vec<Rect>) = if let Some((columns, words)) = &words {
            let tall = words.iter().map(|g| g.size().y).fold(0.0, f32::max);
            let height = (LINE_Y + WORDS_Y + tall + SIDE).max(least);
            let mut x = 0.0;
            let slots = columns
                .iter()
                .map(|column| {
                    let slot = Rect::from_min_size(Pos2::new(x, 0.0), vec2(*column, height));
                    x += column;
                    slot
                })
                .collect();
            (height, slots)
        } else {
            let slots = (0..count)
                .map(|n| Rect::from_min_size(Pos2::new(0.0, n as f32 * least), vec2(width, least)))
                .collect();
            (count as f32 * least, slots)
        };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let slots: Vec<Rect> = slots
            .into_iter()
            .map(|slot| slot.translate(rect.min.to_vec2()))
            .collect();
        let dots: Vec<Pos2> = slots
            .iter()
            .map(|slot| match &words {
                Some(_) => Pos2::new(slot.center().x, slot.top() + LINE_Y),
                None => Pos2::new(slot.left() + UPRIGHT_WORDS_X / 2.0, slot.center().y),
            })
            .collect();
        let responses: Vec<Response> = slots
            .iter()
            .enumerate()
            .map(|(n, slot)| {
                let response = ui
                    .interact(*slot, stop_id(self.id, n), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let said = format!("{}: {}", self.name, self.labels[n]);
                response.widget_info(|| {
                    let on = self.current == Some(n);
                    egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, &said)
                });
                response
            })
            .collect();
        let picked = responses.iter().position(Response::clicked);
        if picked.is_some() {
            crate::ui::feedback_hook::report(
                ui.ctx(),
                nightjar_policy::ui_feedback_contract::Event::Confirm,
            );
        }
        // The press shows at once.
        let current = picked.or(self.current);
        if ui.is_rect_visible(rect) {
            self.paint(ui, &slots, &dots, words.map(|w| w.1), &responses, current);
        }
        let mut control = responses[current.unwrap_or(0)].clone();
        control.rect = rect;
        (picked, control)
    }

    /// The whole row, which has the line stand under the name in every language: less the room of the
    /// Reset that comes with another choice, so that no stop moves away from the pointer that chose it.
    fn width(&self, ui: &Ui) -> f32 {
        let room = ui.available_width();
        let is_under = ui.layout().main_dir() == egui::Direction::LeftToRight;
        if !is_under {
            // The row's first frame, which looks for a place beside the name.
            return room;
        }
        let row = ui.spacing().combo_width.min(room);
        if room < WIDE_FROM {
            return row;
        }
        let reset = Face::new(None, tr("Reset"), Tone::Bare, Size::CONTROL).width(ui)
            + ui.spacing().item_spacing.x;
        row.min(room - reset)
    }

    fn paint(
        &self,
        ui: &Ui,
        slots: &[Rect],
        dots: &[Pos2],
        words: Option<Vec<Arc<egui::Galley>>>,
        responses: &[Response],
        current: Option<usize>,
    ) {
        // A stop's words fill it from side to side: a round look has no room for them in its corners.
        let corner = crate::theme::plugin_metrics::control_u8(radius::CONTROL).min(radius::CONTROL);
        let r = f32::from(corner);
        let mut shapes = Vec::new();
        for (slot, response) in slots.iter().zip(responses) {
            let feel = glass::feel(ui.ctx(), response, 1.0, 1.0);
            paint_lift(&mut shapes, ui.ctx(), *slot, r, feel.lift);
        }
        let on_line = &dots[usize::from(self.auto_first)..];
        if let [first, .., last] = on_line {
            let line = Stroke::new(if high_contrast() { 3.0 } else { 4.0 }, *OUTLINE_VARIANT);
            shapes.push(egui::Shape::line_segment([*first, *last], line));
        }
        for (n, dot) in dots.iter().enumerate() {
            if current == Some(n) {
                shapes.push(egui::Shape::circle_filled(*dot, KNOB, *MOON));
                if high_contrast() {
                    let rim = Stroke::new(2.0, *ON_SURFACE);
                    shapes.push(egui::Shape::circle_stroke(*dot, KNOB + 3.0, rim));
                }
            } else {
                shapes.push(egui::Shape::circle_filled(*dot, DOT, *ON_SURFACE_VARIANT));
            }
        }
        let ink = |n: usize| {
            let lit = responses[n].has_focus()
                || safe_area::shows_hover(ui.ctx(), responses[n].hovered());
            if lit || current == Some(n) {
                *ON_SURFACE
            } else {
                *ON_SURFACE_VARIANT
            }
        };
        match words {
            Some(words) => {
                for (n, galley) in words.into_iter().enumerate() {
                    let at = dots[n] + vec2(0.0, WORDS_Y);
                    shapes.push(egui::Shape::galley(at, galley, ink(n)));
                }
            }
            None => {
                for (n, label) in self.labels.iter().enumerate() {
                    let room = slots[n].width() - UPRIGHT_WORDS_X - SIDE;
                    let galley = ui.painter().layout(
                        (*label).to_owned(),
                        semibold(text::LABEL),
                        Color32::PLACEHOLDER,
                        room,
                    );
                    let at = Pos2::new(
                        slots[n].left() + UPRIGHT_WORDS_X,
                        slots[n].center().y - galley.size().y / 2.0,
                    );
                    shapes.push(egui::Shape::galley(at, galley, ink(n)));
                }
            }
        }
        ui.painter().extend(shapes);
        for (slot, response) in slots.iter().zip(responses) {
            focus_ring(ui, slot.shrink(2.0), response, corner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACING: [&str; 5] = [
        "Ultra low latency",
        "Low latency",
        "Balanced",
        "Balanced with a frame rate limit",
        "Smoothest video (more delay)",
    ];

    /// The slots and texts of the pacing line in a row's room of `width` under its name.
    fn drawn(width: f32, tv: bool, labels: &[&str]) -> (Vec<Rect>, Vec<Rect>) {
        crate::theme::own_palette();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let (mut slots, mut texts) = (Vec::new(), Vec::new());
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().combo_width = width;
                    let stops = Stops {
                        id: "stops-test",
                        name: "Frame pacing",
                        labels,
                        current: Some(1),
                        auto_first: false,
                        tv,
                    };
                    stops.show(ui);
                });
            });
            output.textures_delta.clear();
            slots = (0..labels.len())
                .map(|n| {
                    ctx.read_response(Id::unique(("stops-test", n)))
                        .expect("a stop")
                        .rect
                })
                .collect();
            texts.clear();
            for clipped in &output.shapes {
                words_in(&clipped.shape, &mut texts);
            }
        }
        (slots, texts)
    }

    fn words_in(shape: &egui::Shape, out: &mut Vec<Rect>) {
        match shape {
            egui::Shape::Text(text) => {
                out.push(text.galley.rect.translate(text.pos.to_vec2()));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| words_in(s, out)),
            _ => {}
        }
    }

    #[test]
    fn a_stop_with_a_long_word_takes_room_from_the_others() {
        assert_eq!(columns(&[50.0, 60.0, 70.0], 300.0), Some(vec![100.0; 3]));
        assert_eq!(
            columns(&[50.0, 140.0, 70.0], 300.0),
            Some(vec![80.0, 140.0, 80.0])
        );
        assert_eq!(
            columns(&[50.0, 140.0, 90.0], 300.0),
            Some(vec![70.0, 140.0, 90.0])
        );
        assert_eq!(columns(&[150.0, 100.0, 60.0], 300.0), None);
    }

    /// Every stop is a full target with its words inside it, clear of its neighbours, from a phone to a TV.
    #[test]
    fn the_stops_share_one_line_and_stand_upright_where_the_words_need_it() {
        let german = [
            "Extrem niedrige Latenz",
            "Niedrige Latenz",
            "Ausgewogen",
            // Wider than an even share.
            "Ausgewogen mit Bildratenbegrenzung",
            "Flüssigstes Video (mehr Verzögerung)",
        ];
        for (width, tv, labels, upright) in [
            (684.0, false, PACING, false),
            (684.0, true, PACING, false),
            (684.0, false, german, false),
            (340.0, false, german, true),
        ] {
            let (slots, texts) = drawn(width, tv, &labels);
            let least = if tv { 72.0 } else { 48.0 };
            assert_eq!(texts.len(), labels.len());
            for (slot, words) in slots.iter().zip(&texts) {
                assert!(slot.height() >= least && slot.width() >= least, "{slot:?}");
                assert!(
                    slot.expand(0.5).contains_rect(*words),
                    "{words:?} in {slot:?}"
                );
                assert!(slot.right() <= width + 0.5, "{slot:?} in {width}");
            }
            let one_line = slots.iter().all(|slot| slot.top() == slots[0].top());
            assert_eq!(one_line, !upright, "{width}: {slots:?}");
            for pair in slots.windows(2) {
                assert!(
                    !pair[0].shrink(0.5).intersects(pair[1].shrink(0.5)),
                    "{pair:?} overlap"
                );
            }
        }
    }
}
