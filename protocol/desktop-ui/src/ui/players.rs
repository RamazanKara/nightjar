//! Who is Player 1: the connected controllers in a list where a press changes one's place. The
//! Control Center of every Nightjar with this UI and the Controller settings show the same rows; the
//! order itself is `policy::controller::player_order`.

use egui::{Context, Id, Response, Ui};
use nightjar_policy::controller::player_order::Hello;

use crate::glyphs::Icon;
use crate::menu_style;
use crate::pads_view::PlayerRow;

/// What the list asks for, by [`PlayerRow::id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerAction {
    /// This controller rumbles for a moment, so the player sees which one it is.
    Hello(u32),
    /// It takes [`PlayerRow::to`], and the controller there takes its number.
    Change(u32),
}

/// The list in the Control Center. Each line says under the controller's name what a press does.
pub fn list(ui: &mut Ui, rows: &[PlayerRow]) -> Vec<PlayerAction> {
    let mut watch = Watch::default();
    for row in rows {
        let (title, action) = (row.title(), row.action());
        let id = row_id(row);
        let response = menu_style::explained_as(ui, id, Icon::Controller, &title, &action);
        watch.row(row, &response);
    }
    watch.end(ui.ctx())
}

/// A line is its controller's, not its place's: the focus goes along when the two change.
pub(super) fn row_id(row: &PlayerRow) -> Id {
    Id::unique(("player", row.id))
}

/// Follows the focus over the lines of one list, for as long as it is drawn.
#[derive(Default)]
pub(super) struct Watch {
    focused: Option<u32>,
    pressed: Option<u32>,
}

impl Watch {
    pub(super) fn row(&mut self, row: &PlayerRow, response: &Response) {
        if response.has_focus() {
            self.focused = Some(row.id);
        }
        if response.clicked() {
            self.pressed = Some(row.id);
        }
    }

    pub(super) fn end(self, ctx: &Context) -> Vec<PlayerAction> {
        let id = Id::unique("players hello");
        let (now, pass) = (
            ctx.input(|i| (i.time * 1000.0) as u64),
            ctx.cumulative_pass_nr(),
        );
        let (mut hello, last) = ctx
            .data(|d| d.get_temp::<(Hello<u32>, u64)>(id))
            .unwrap_or_default();
        // The list was closed in between, so its focus is a new one.
        if last + 1 < pass {
            hello = Hello::default();
        }
        let mut actions = Vec::new();
        if let Some(pressed) = self.pressed {
            hello.pressed(pressed, now);
            actions.push(PlayerAction::Change(pressed));
            actions.push(PlayerAction::Hello(pressed));
        } else if let Some(due) = hello.focus(self.focused, now) {
            actions.push(PlayerAction::Hello(due));
        }
        if let Some(ms) = hello.due_in(now) {
            ctx.request_repaint_after(std::time::Duration::from_millis(ms + 1));
        }
        ctx.data_mut(|d| d.insert_temp(id, (hello, pass)));
        actions
    }
}

#[cfg(test)]
#[path = "players_tests.rs"]
mod tests;
