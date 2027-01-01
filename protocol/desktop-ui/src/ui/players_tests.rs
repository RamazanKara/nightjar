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

    fn focus(&self, id: u32) {
        let row = rows(&[1, 2, 3]).into_iter().find(|row| row.id == id);
        self.ctx
            .memory_mut(|m| m.request_focus(row_id(&row.unwrap())));
    }
}

#[test]
fn a_press_changes_places_and_the_focus_stays_with_the_controller() {
    let mut page = Page::new();
    page.at(0.0, &[1, 2, 3], false);
    page.focus(3);
    page.at(0.1, &[1, 2, 3], false);
    assert_eq!(
        page.at(0.2, &[1, 2, 3], true),
        [PlayerAction::Change(3), PlayerAction::Hello(3)]
    );
    // It is Player 2 now. The focus went along, and staying there says nothing more.
    assert_eq!(page.at(5.0, &[1, 3, 2], false), []);
    assert_eq!(
        page.at(5.1, &[1, 3, 2], true),
        [PlayerAction::Change(3), PlayerAction::Hello(3)]
    );
}

#[test]
fn a_controller_rumbles_once_the_focus_rests_on_it() {
    let mut page = Page::new();
    page.at(0.0, &[1, 2, 3], false);
    for (at, id) in [(0.1, 1), (0.2, 2), (0.3, 3)] {
        page.focus(id);
        assert_eq!(page.at(at, &[1, 2, 3], false), [], "only running past");
    }
    assert_eq!(page.at(0.9, &[1, 2, 3], false), [PlayerAction::Hello(3)]);
    assert_eq!(page.at(2.0, &[1, 2, 3], false), []);
}
