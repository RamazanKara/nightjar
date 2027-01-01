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

/// The list in the Control Center. Each line says under the controller's name what a press does;
/// Player 1's only says who it is.
pub fn list(ui: &mut Ui, rows: &[PlayerRow]) -> Vec<PlayerAction> {
    let mut watch = Watch::default();
    for (place, row) in rows.iter().enumerate() {
        let (title, action) = (row.title(), row.action());
        let id = line_id(place);
        let response = menu_style::list_line(ui, id, Icon::Controller, &title, action.as_deref());
        watch.line(place, row, &response);
    }
    watch.end(ui.ctx())
}

/// A line is its place's, not its controller's: the focus stays when the two change, as Player 1's
/// line takes none.
pub(super) fn line_id(place: usize) -> Id {
    Id::unique(("player", place))
}

/// Follows the focus over the lines of one list, for as long as it is drawn.
#[derive(Default)]
pub(super) struct Watch {
    /// A line and its controller.
    focused: Option<(usize, u32)>,
    pressed: Option<(usize, u32)>,
}

impl Watch {
    pub(super) fn line(&mut self, place: usize, row: &PlayerRow, response: &Response) {
        if response.has_focus() {
            self.focused = Some((place, row.id));
        }
        if response.clicked() {
            self.pressed = Some((place, row.id));
        }
    }

    pub(super) fn end(self, ctx: &Context) -> Vec<PlayerAction> {
        let id = Id::unique("players hello");
        let (now, pass) = (
            ctx.input(|i| (i.time * 1000.0) as u64),
            ctx.cumulative_pass_nr(),
        );
        let (mut hello, last) = ctx
            .data(|d| d.get_temp::<(Hello<usize>, u64)>(id))
            .unwrap_or_default();
        // The list was closed in between, so its focus is a new one.
        if last + 1 < pass {
            hello = Hello::default();
        }
        let mut actions = Vec::new();
        if let Some((place, id)) = self.pressed {
            // The first line can be pressed while Player 1 is away, and takes no focus from then on.
            let stays = place.max(1);
            if stays != place {
                ctx.memory_mut(|m| m.request_focus(line_id(stays)));
            }
            hello.pressed(stays, now);
            actions.push(PlayerAction::Change(id));
            actions.push(PlayerAction::Hello(id));
        } else {
            let due = hello.focus(self.focused.map(|(place, _)| place), now);
            let controller = due.and(self.focused).map(|(_, id)| id);
            actions.extend(controller.map(PlayerAction::Hello));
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
