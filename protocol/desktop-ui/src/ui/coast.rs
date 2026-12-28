//! A finger that comes down on what still coasts after a flick stops it and presses nothing, as
//! everywhere on a phone. egui stops the page too, but takes the finger's release for a click on
//! whatever was under it.
//!
//! A row that scrolls sideways keeps a finger only while that moves sideways: moved up or down, it
//! scrolls the page the row is on.

use egui::{Context, Event, LayerId, PointerButton, Pos2, RawInput, Rect, Ui, Vec2, vec2};

#[derive(Default)]
struct Coast {
    /// What still coasted when the last pass drew it.
    moving: Vec<(LayerId, Rect)>,
    /// Where a press landed on one of them, in the pass it did.
    landed: Option<(LayerId, Pos2)>,
    /// egui's own longest click, kept while the press that landed there can be none.
    click: Option<f64>,
    /// The finger in a sideways row has shown which way it goes, and keeps to it until it lifts.
    decided: bool,
    /// It goes up or down: the page around the row is to take it, in the pass that shows it.
    handed: bool,
}

impl egui::Plugin for Coast {
    fn debug_name(&self) -> &'static str {
        "nightjar-coast"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        // Restore the shared click threshold before another button or a different page uses it.
        if self.click.is_some()
            && !ui.input(|i| i.pointer.primary_down())
            && let Some(usual) = self.click.take()
        {
            ui.ctx().options_mut(|o| o.input_options.max_click_duration = usual);
        }
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        let moving = std::mem::take(&mut self.moving);
        self.landed = None;
        self.handed = false;
        for event in &input.events {
            let Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                ..
            } = event
            else {
                continue;
            };
            self.decided = false;
            // The bars float over the page in layers of their own, and go on taking taps.
            self.landed = ctx
                .layer_id_at(*pos)
                .filter(|top| moving.iter().any(|(l, r)| l == top && r.contains(*pos)))
                .map(|layer| (layer, *pos));
            if self.landed.is_some() == self.click.is_some() {
                continue;
            }
            ctx.options_mut(|options| {
                let longest = &mut options.input_options.max_click_duration;
                if let Some(usual) = self.click.take() {
                    *longest = usual;
                } else {
                    // Less than no time: not even a press let go of at once is a click.
                    self.click = Some(std::mem::replace(longest, -1.0));
                }
            });
        }
    }
}

/// Call after each pass of a scroll area a finger can flick.
pub(super) fn note<R>(ui: &Ui, list: &egui::scroll_area::ScrollAreaOutput<R>) {
    if list.state.velocity() != Vec2::ZERO {
        let area = (ui.layer_id(), list.inner_rect);
        let coast = ui.ctx().plugin_or_default::<Coast>();
        coast.lock().moving.push(area);
    }
}

/// Call last in the content of an area that scrolls down and holds others that scroll sideways: a
/// finger that lands on one of those holds only that one, and the page would coast on.
pub(super) fn stop_under_finger(ui: &Ui) {
    let landed = ui
        .ctx()
        .plugin_opt::<Coast>()
        .and_then(|coast| coast.lock().landed);
    if landed.is_some_and(|(layer, at)| layer == ui.layer_id() && ui.clip_rect().contains(at)) {
        // Being sent anywhere ends an area's coasting. This is where it already is.
        let here = vec2(0.0, 0.01);
        ui.scroll_with_delta_animation(here, egui::style::ScrollAnimation::none());
    }
}

/// [`note`] for a row that scrolls sideways in a page that scrolls down.
pub(super) fn note_row<R>(ui: &Ui, row: &egui::scroll_area::ScrollAreaOutput<R>) {
    note(ui, row);
    let ctx = ui.ctx();
    if !ctx.is_being_dragged(finger_on(row)) {
        return;
    }
    let moved = ctx
        .input(|i| i.pointer.total_drag_delta())
        .unwrap_or_default();
    // Shorter than this it may still be a tap.
    if moved.length() <= ctx.options(|o| o.input_options.max_click_dist) {
        return;
    }
    let coast = ctx.plugin_or_default::<Coast>();
    let mut coast = coast.lock();
    if !std::mem::replace(&mut coast.decided, true) {
        coast.handed = moved.y.abs() > moved.x.abs();
    }
}

/// Call after a page that scrolls down: it takes the finger a row on it hands over.
pub(super) fn take_from_row<R>(ui: &Ui, page: &egui::scroll_area::ScrollAreaOutput<R>) {
    let handed = ui
        .ctx()
        .plugin_opt::<Coast>()
        .is_some_and(|coast| std::mem::take(&mut coast.lock().handed));
    if handed {
        ui.ctx().set_dragged_id(finger_on(page));
    }
}

/// What egui drags when a finger scrolls `area`.
fn finger_on<R>(area: &egui::scroll_area::ScrollAreaOutput<R>) -> egui::Id {
    area.id.with("area")
}
