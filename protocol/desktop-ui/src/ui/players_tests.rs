//! The list of players: what a press and a resting focus ask for.

use egui::{Event, Key, Modifiers, RawInput};

use super::*;

fn rows(order: &[u32]) -> Vec<PlayerRow> {
    crate::pads_view::player_rows(
        (0..)
            .zip(order)
            .map(|(n, &id)| (id, n, format!("Pad {id}"))),
    )
}

struct Page {
    ctx: Context,
    now: f64,
}

impl Page {
    fn new() -> Self {
        let ctx = Context::default();
        crate::theme::apply(&ctx);
        Self { ctx, now: 0.0 }
    }

    fn at(&mut self, now: f64, order: &[u32], press: bool) -> Vec<PlayerAction> {
        self.now = now;
        let mut input = RawInput {
            time: Some(now),
            ..Default::default()
        };
        for pressed in [true, false] {
            if press {
                input.events.push(Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
        }
        let mut asked = Vec::new();
        let mut output = self.ctx.run_ui(input, |ui| {
            asked.extend(list(ui, &rows(order)));
        });
        output.textures_delta.clear();
        asked
    }

    fn focus(&self, place: usize) {
        self.ctx.memory_mut(|m| m.request_focus(line_id(place)));
    }
}

#[test]
fn a_press_makes_player_1_and_the_focus_stays_where_it_is() {
    let mut page = Page::new();
    page.at(0.0, &[1, 2, 3], false);
    page.focus(2);
    page.at(0.1, &[1, 2, 3], false);
    assert_eq!(
        page.at(0.2, &[1, 2, 3], true),
        [PlayerAction::Change(3), PlayerAction::Hello(3)]
    );
    // The line has the one that was Player 1 now. It didn't get the focus, so it stays still.
    assert_eq!(page.at(5.0, &[3, 2, 1], false), []);
    assert_eq!(
        page.at(5.1, &[3, 2, 1], true),
        [PlayerAction::Change(1), PlayerAction::Hello(1)]
    );
}

#[test]
fn player_1_is_only_named() {
    let mut page = Page::new();
    page.at(0.0, &[1, 2], false);
    page.focus(0);
    page.at(0.1, &[1, 2], false);
    assert_eq!(page.at(2.0, &[1, 2], true), [], "no focus and no press");
}

#[test]
fn a_controller_rumbles_once_the_focus_rests_on_it() {
    let mut page = Page::new();
    page.at(0.0, &[1, 2, 3, 4], false);
    for (at, place) in [(0.1, 1), (0.2, 2), (0.3, 3)] {
        page.focus(place);
        assert_eq!(page.at(at, &[1, 2, 3, 4], false), [], "only running past");
    }
    assert_eq!(page.at(0.9, &[1, 2, 3, 4], false), [PlayerAction::Hello(4)]);
    assert_eq!(page.at(2.0, &[1, 2, 3, 4], false), []);
}

#[test]
fn every_tile_of_the_page_is_as_high_as_the_lines() {
    let ctx = Context::default();
    crate::theme::apply(&ctx);
    let mut heights = Vec::new();
    for _ in 0..2 {
        heights.clear();
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            let wide = ui.available_width();
            let card = crate::ui::control_center_cards::Card {
                icon: Some(Icon::Controller),
                label: "PC keyboard",
                state: None,
                on: None,
                cap: None,
            };
            let id = Id::unique("keyboard");
            let card = crate::ui::control_center_cards::card(ui, id, wide, &card);
            heights.push(card.rect.height());
            for (place, row) in rows(&[1, 2]).iter().enumerate() {
                let (title, action) = (row.title(), row.action());
                let id = line_id(place);
                let line =
                    menu_style::list_line(ui, id, Icon::Controller, &title, action.as_deref());
                heights.push(line.rect.height());
            }
        });
        output.textures_delta.clear();
    }
    assert!(heights.iter().all(|h| *h == heights[0]), "{heights:?}");
}
