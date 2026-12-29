//! The button hints: what Go and More do to what has the focus, on the keys of the device in the hand.
//! On a TV the page continues beneath the hints while the focused row stays above them.

use super::*;
use crate::glyphs;
use crate::input_source::InputSource;

impl Launcher {
    /// Whether this page keeps a line for hints: its items have options, and a device with buttons is in
    /// use. The line stays while the focus moves, so nothing jumps.
    pub(in crate::ui) fn wants_hints(&self) -> bool {
        self.input_source != InputSource::None
            && self.work_host.is_none()
            && matches!(
                self.screen,
                Screen::Home
                    | Screen::AllGames
                    | Screen::Apps(_)
                    | Screen::Hosts
                    | Screen::Game { .. }
            )
    }

    pub(in crate::ui) fn paint_hints(&self, page: &Ui, view: &View<'_>) {
        const BETWEEN: f32 = 24.0;
        const CAP_GAP: f32 = 8.0;
        const PLATE_PAD: Vec2 = vec2(10.0, 16.0);
        const PLATE_ROUND: f32 = 12.0;
        let ctx = page.ctx();
        let Some(up) = frame::hints_at(ctx) else {
            return;
        };
        if self.panel_is_up(view) {
            return;
        }
        let Some(go) = hint_said(ctx) else { return };
        let swap = self.settings.swap_face_buttons;
        let screen = ctx.content_rect();
        let left = screen.left() + frame::margins(ctx).0;
        let mut x = left;
        let y = screen.bottom() - up;
        let plate = page.painter().add(egui::Shape::Noop);
        let hints = [
            (self.input_source.go(swap), tr(go)),
            (self.input_source.more(swap), tr("Options")),
        ];
        for (pieces, word) in hints {
            // No word for a press this device has no key for.
            if pieces.is_empty() {
                continue;
            }
            x += glyphs::paint_hint(page, pos2(x, y), &pieces) + CAP_GAP;
            let word = page.painter().layout_no_wrap(
                word.to_owned(),
                regular(t::TYPE_CAPTION_SIZE),
                *ON_SURFACE_VARIANT,
            );
            let width = word.size().x;
            let at = pos2(x, y - word.size().y / 2.0);
            page.painter().galley(at, word, *ON_SURFACE_VARIANT);
            x += width + BETWEEN;
        }
        // Covers and their words pass beneath a TV's hints.
        if frame::runs_under_hints(ctx) && x > left {
            let words = Rect::from_min_max(pos2(left, y), pos2(x - BETWEEN, y));
            let fill = frame::canvas(ctx).gamma_multiply(frame::under_hints(ctx));
            let bounds = words.expand2(PLATE_PAD);
            // The plate extends above the footer into the last clickable part of the page.
            page.interact(bounds, Id::unique("hint-plate"), Sense::CLICK | Sense::DRAG);
            let shape = egui::Shape::rect_filled(bounds, PLATE_ROUND, fill);
            page.painter().set(plate, shape);
        }
    }
}
