//! A row's words beside its control. The words stand level with the control, 12 clear of the lines over
//! and under the row; where both have no room beside each other the control goes under them, as wide as
//! the row. [`row`] is the usual one: a name, one muted line and a control.

use super::*;
use egui::Galley;

/// Between two lines of a row's words.
const LINE_GAP: f32 = 2.0;
/// Over and under the words, with the margin the row has itself.
const AIR: f32 = 2.0;
/// The least words with a line about them keep beside a control.
const WORDS_MIN: f32 = 200.0;
/// And the most of a narrow row they ask for.
const WORDS_SHARE: f32 = 0.62;
/// The room a control is given before it was drawn once: a switch's, so each is drawn beside its words
/// first and says how wide it is.
const CONTROL_FIRST: Vec2 = vec2(48.0, 0.0);
/// A row narrower than this is a phone's or a small window's: its lists are as wide as their value.
const WIDE_FROM: f32 = 520.0;
/// The least width of a list in a narrow row.
const LIST_MIN: f32 = 96.0;

/// One of the lines a row says, laid out.
pub(crate) struct WordLine {
    pub galley: Arc<Galley>,
    /// 1, or less while it fades in.
    pub strength: f32,
    /// More words on the same line.
    pub after: Option<Arc<Galley>>,
}

impl WordLine {
    pub(crate) fn new(ui: &Ui, words: &str, font: egui::FontId, ink: Color32, width: f32) -> Self {
        let galley = ui.painter().layout(words.to_owned(), font, ink, width);
        Self {
            galley,
            strength: 1.0,
            after: None,
        }
    }

    /// A row's name.
    pub(crate) fn name(ui: &Ui, words: &str, width: f32) -> Self {
        Self::new(ui, words, semibold(text::BODY), *ON_SURFACE, width)
    }

    /// The muted line about it.
    pub(crate) fn muted(ui: &Ui, words: &str, width: f32) -> Self {
        Self::new(ui, words, regular(text::LABEL), *ON_SURFACE_VARIANT, width)
    }
}

/// How a row's words and its control share the row.
pub(crate) struct Sharing {
    /// Keeps the control's size from one frame to the next.
    pub key: Id,
    /// The least width of the words beside the control.
    pub words_min: f32,
    /// What a list under the words leaves free at its end, for a button that follows it.
    pub list_end: f32,
}

impl Sharing {
    /// For the row that `ui` is, with the name `name` and whether a line about it follows.
    pub(crate) fn of(ui: &Ui, name: &str, has_line: bool) -> Self {
        let words_min = if has_line {
            WORDS_MIN
        } else {
            name_width(ui, name).min(WORDS_MIN)
        };
        Self {
            key: ui.unique_id().with("row-control"),
            words_min,
            list_end: 0.0,
        }
    }
}

/// How wide a row's name is in one line.
pub(crate) fn name_width(ui: &Ui, name: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(name.to_owned(), semibold(text::BODY), Color32::PLACEHOLDER)
        .size()
        .x
}

/// Draws what a [`group_row`] holds: the lines `words` lays out for a width, and `control`. The control is
/// the row's first part in either arrangement, so it keeps its id and the focus when they change.
pub(crate) fn words_and_control<R>(
    ui: &mut Ui,
    sharing: &Sharing,
    words: impl FnOnce(&Ui, f32) -> Vec<WordLine>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let place = ui.available_rect_before_wrap();
    let width = place.width();
    let narrow = width < WIDE_FROM;
    let key = sharing.key.with(narrow);
    let (taken, drawn_in) = ui
        .data(|d| d.get_temp::<(Vec2, u64)>(key))
        .unwrap_or((CONTROL_FIRST, 0));
    let under = sharing.words_min.min(width * WORDS_SHARE)
        + crate::theme::plugin_metrics::gap(space::L)
        + taken.x
        > width;
    let words_w = if under {
        width
    } else {
        width - taken.x - crate::theme::plugin_metrics::gap(space::L)
    };
    let lines = words(ui, words_w);
    let gaps = lines.len().saturating_sub(1) as f32 * LINE_GAP;
    let words_h = lines.iter().map(|l| l.galley.size().y).sum::<f32>() + gaps;

    let target = design_tokens::SIZE_TOUCH_MIN;
    let (height, slot, layout) = if under {
        // The ring of a button there keeps clear of the words.
        let top = place.top() + AIR + words_h + crate::theme::plugin_metrics::gap(space::M);
        let slot = Rect::from_min_size(Pos2::new(place.left(), top), vec2(width, target));
        let layout = Layout::left_to_right(Align::Center).with_main_wrap(true);
        (AIR + words_h, slot, layout)
    } else {
        let height = (words_h + 2.0 * AIR).max(target).max(taken.y);
        // Drawn from the row's end with the whole row to itself, so what grows with its room (a slider)
        // comes out in its full size and goes under the words where that is too much beside them.
        let top = place.top() + (height - target) / 2.0;
        let slot = Rect::from_min_size(Pos2::new(place.left(), top), vec2(width, target));
        let layout = Layout::right_to_left(Align::Center).with_cross_justify(true);
        (height, slot, layout)
    };
    let mut held = ui.new_child(
        UiBuilder::new()
            .id_salt("row-control")
            .max_rect(slot)
            .layout(layout),
    );
    held.spacing_mut().interact_size.y = target;
    if under {
        held.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::S);
        held.spacing_mut().combo_width = (width - sharing.list_end).max(LIST_MIN);
    } else if narrow {
        held.spacing_mut().combo_width = LIST_MIN;
    }
    let out = control(&mut held);
    let drawn = held.min_rect();
    // Under the words a control fills the row, which says nothing of the room it needs beside them.
    let pass = ui.ctx().cumulative_pass_nr();
    if !under && drawn_in != pass {
        let size = drawn.size();
        ui.data_mut(|d| d.insert_temp(key, (size, pass)));
        if (size - taken).abs().max_elem() > 0.5 {
            ui.ctx().request_repaint();
        }
    }

    let top = if under {
        place.top() + AIR
    } else {
        place.top() + (height - words_h) / 2.0
    };
    let mut said = ui.new_child(
        UiBuilder::new()
            .id_salt("row-words")
            .max_rect(Rect::from_min_size(
                Pos2::new(place.left(), top),
                vec2(words_w, words_h),
            ))
            .layout(Layout::top_down(Align::Min)),
    );
    said.spacing_mut().item_spacing.y = LINE_GAP;
    for line in lines {
        said.scope(|ui| {
            ui.multiply_opacity(line.strength);
            let first = ui.label(line.galley).rect;
            if let Some(after) = line.after {
                let at = first.right_top() + vec2(crate::theme::plugin_metrics::gap(space::S), 0.0);
                let place = Rect::from_min_size(at, after.size());
                ui.put(place, egui::Label::new(after));
            }
        });
    }
    let bottom = (place.top() + height).max(drawn.bottom());
    ui.advance_cursor_after_rect(Rect::from_min_max(
        place.min,
        Pos2::new(place.right(), bottom),
    ));
    out
}

/// A settings row: label and description on the left, the control on the right.
/// Every row takes the settings column's width at most, so rows line up on every page.
pub(crate) fn row(
    ui: &mut Ui,
    label: &str,
    description: &str,
    control: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let mut out = None;
    group_row(ui, |ui| {
        let sharing = Sharing::of(ui, tr(label), !description.is_empty());
        let words = |ui: &Ui, width: f32| {
            let mut lines = vec![WordLine::name(ui, tr(label), width)];
            if !description.is_empty() {
                lines.push(WordLine::muted(ui, tr(description), width));
            }
            lines
        };
        out = Some(words_and_control(ui, &sharing, words, |ui| {
            let response = control(ui);
            name_for_readers(ui, &response, label, description);
            response
        }));
    });
    out.expect("control drawn")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two rows with a name, a line and a button in a window `width` wide: the first row, its button and
    /// where its texts are.
    fn drawn(ctx: &egui::Context, width: f32) -> (Rect, Response, Vec<Rect>) {
        let mut out = None;
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                ..Default::default()
            };
            let (mut place, mut button) = (Rect::NOTHING, None);
            let mut output = ctx.run_ui(input, |ui| {
                place = group_row(ui, |ui| {
                    let sharing = Sharing::of(ui, "Name", true);
                    let words = |ui: &Ui, width: f32| {
                        vec![
                            WordLine::name(ui, "Name", width),
                            WordLine::muted(
                                ui,
                                "What the row is about, in a line of its own.",
                                width,
                            ),
                        ]
                    };
                    button = Some(words_and_control(ui, &sharing, words, |ui| {
                        quiet_button(ui, "Edit")
                    }));
                });
            });
            output.textures_delta.clear();
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                words_in(&clipped.shape, &mut texts);
            }
            out = Some((place, button.expect("the button"), texts));
        }
        out.expect("drawn")
    }

    fn words_in(shape: &egui::Shape, out: &mut Vec<Rect>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() != "Edit" => {
                out.push(Rect::from_min_size(text.pos, text.galley.size()));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| words_in(s, out)),
            _ => {}
        }
    }

    /// The words stand level with the control and clear of the row's lines. Where there is no room the
    /// control goes under them, as the same widget: it keeps the focus.
    #[test]
    fn words_stand_level_with_the_control_or_over_it() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let (row, wide, words) = drawn(&ctx, 700.0);
        assert_eq!(words.len(), 2, "a name and a line");
        let block = words[0].union(words[1]);
        assert!(
            (block.center().y - wide.rect.center().y).abs() < 1.0,
            "{block:?} beside {:?}",
            wide.rect
        );
        assert!(
            block.top() >= row.top() + 11.0 && block.bottom() <= row.bottom() - 11.0,
            "{block:?} in {row:?}"
        );
        assert!(block.right() < wide.rect.left());
        let (row, narrow, words) = drawn(&ctx, 200.0);
        let block = words[0].union(words[1]);
        assert!(
            narrow.rect.top() > block.bottom() && row.contains_rect(narrow.rect),
            "{:?} under {block:?}",
            narrow.rect
        );
        assert_eq!(wide.id, narrow.id, "the same widget in both");
    }

    /// A slider has a rail to drag along at every width: beside the words in a wide row, under them in a
    /// phone's, where it takes the row. Its value ends the row in both, after the rail.
    #[test]
    fn a_slider_keeps_its_length_and_ends_in_its_value() {
        // The unit is a text of its own after the number.
        fn value_at(shape: &egui::Shape) -> Option<Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == "40" => {
                    Some(Rect::from_min_size(text.pos, text.galley.size()))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(value_at),
                _ => None,
            }
        }
        for (width, least) in [(700.0, 270.0), (360.0, 300.0)] {
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx);
            let mut slid = Rect::NOTHING;
            let mut said = None;
            let mut value = 40_u32;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    group_row(ui, |ui| {
                        let sharing = Sharing::of(ui, "Name", true);
                        let words = |ui: &Ui, width: f32| vec![WordLine::name(ui, "Name", width)];
                        slid = words_and_control(ui, &sharing, words, |ui| {
                            ui.scope(|ui| {
                                slider(
                                    ui,
                                    &mut value,
                                    0..=100,
                                    5.0,
                                    percent,
                                    |rail| rail,
                                    |field| field.suffix("%"),
                                );
                            })
                            .response
                            .rect
                        });
                    });
                });
                output.textures_delta.clear();
                said = output.shapes.iter().find_map(|c| value_at(&c.shape));
            }
            let said = said.expect("the value");
            assert!(
                said.center().x > slid.right() - 48.0 && slid.right() >= width - 24.0,
                "the value {said:?} ends {slid:?} in {width}"
            );
            assert!(
                slid.width() >= least && slid.left() >= 0.0 && slid.right() <= width,
                "{slid:?} in {width}"
            );
        }
    }
}
