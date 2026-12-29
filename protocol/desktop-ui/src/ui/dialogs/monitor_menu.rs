//! The list of the PC's monitors a stream can start on: under the button beside Play, and behind
//! "Play on monitor…" in a game's menu, where choosing one starts the game.

use super::menus::{
    MENU_MARGIN, ROW_GAP, SheetRow, menu_list, menu_room, menu_shell, sheet_line, sheet_width,
};
use super::*;
use crate::ui::game::monitor::{details, title};
use rubylight_native_api::launch_monitor::LaunchMonitor;

/// The PC's own choice and its monitors, with a mark on the one chosen. The outcome counts the PC's
/// own choice as 0. Opened by a key the ring is on the chosen one; by the pointer there is none
/// until a key asks for it.
pub(in crate::ui) fn monitor_sheet(
    ctx: &egui::Context,
    anchor: Anchor,
    monitors: &[LaunchMonitor],
    picked: Option<&str>,
    focus_first: bool,
) -> (MenuOutcome, bool) {
    let chosen = picked
        .and_then(|id| monitors.iter().position(|monitor| monitor.id == id))
        .map_or(0, |n| n + 1);
    // What a row stands for, which outlives its place in the list.
    let mut rows = vec![(
        String::new(),
        tr("PC default").to_owned(),
        tr("The PC picks the monitor.").to_owned(),
    )];
    rows.extend(monitors.iter().map(|monitor| {
        let named = title(monitor, monitors);
        (monitor.id.clone(), named, details(monitor, monitors))
    }));
    let mut outcome = MenuOutcome::Open;
    let mut focused = false;
    let dismissed = menu_shell(ctx, "monitor-sheet", anchor, |ui, id| {
        let width = sheet_width(ui, rows.iter().map(|(_, name, line)| (&**name, &**line)));
        ui.set_width(width);
        ui.ctx().accesskit_node_builder(ui.layer_id().id, |menu| {
            menu.set_label(tr("Play on monitor…"));
        });
        let screen = ctx.content_rect();
        let room = menu_room(ctx, screen, anchor).height() - 16.0 - 2.0 * MENU_MARGIN;
        ui.set_max_height(room);
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        menu_list(ui, id, room.max(CONTROL_HEIGHT), |ui| {
            let drawn: Vec<Response> = rows
                .iter()
                .enumerate()
                .map(|(n, (key, name, line))| {
                    let row = SheetRow {
                        name,
                        line,
                        chosen: n == chosen,
                        enabled: true,
                    };
                    ui.push_id(key, |ui| {
                        sheet_line(ui, row, |ui, at| {
                            let icon = if n == 0 { Icon::Gear } else { Icon::Monitor };
                            let rect = Rect::from_center_size(at, Vec2::splat(20.0));
                            icons::paint(ui.painter(), icon, rect, *ON_SURFACE_VARIANT);
                        })
                    })
                    .inner
                })
                .collect();
            let asked = ui.input(|i| {
                [Key::ArrowDown, Key::ArrowUp, Key::Tab]
                    .iter()
                    .any(|key| i.key_pressed(*key))
            });
            let by_key = asked && !drawn.iter().any(Response::has_focus);
            if focus_first || by_key {
                drawn[chosen].request_focus();
                drawn[chosen].scroll_to_me(None);
                focused = true;
                // That key's move ends here, not one further.
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            // A new answer of the PC can move the rows while a button is held.
            if let Some(n) = drawn
                .iter()
                .zip(&rows)
                .position(|(row, (key, ..))| clicked_for(row, key))
            {
                outcome = MenuOutcome::Chosen(n);
            }
        });
    });
    if dismissed && outcome == MenuOutcome::Open {
        outcome = MenuOutcome::Dismissed;
    }
    (outcome, focused)
}

impl Launcher {
    /// Whether a game's menu offers to choose the monitor and play. On the game's own page the
    /// button beside Play does.
    pub(super) fn offers_play_on(&self, host: &Host, game: GameTarget) -> bool {
        if matches!(self.screen, Screen::Game { .. }) || self.monitors_for(host, game).is_empty() {
            return false;
        }
        match (game, self.library_game(host, game)) {
            (GameTarget::Library { .. }, Some(entry)) => {
                self.play_state(host, &Source::of(host), entry).can_play
            }
            _ => true,
        }
    }

    /// Whether the menu of `game` that is open now has the row for it. The monitors can arrive or go
    /// while it is open, and UIKit closes a sheet whose rows change, under the finger that was about
    /// to choose. So a sheet keeps what was known when it opened, and the next one has the rest.
    pub(super) fn has_play_on_row(
        &self,
        #[cfg_attr(not(any(target_os = "ios", test)), expect(unused_variables))]
        ctx: &egui::Context,
        host: &Host,
        game: GameTarget,
    ) -> bool {
        let offers = self.offers_play_on(host, game);
        #[cfg(any(target_os = "ios", test))]
        if self.uses_touch_menus() {
            let frame = ctx.cumulative_frame_nr();
            let key = Id::unique(("game-sheet-play-on", host.id, game));
            return ctx.data_mut(|d| {
                let shown = d
                    .get_temp::<(u64, bool)>(key)
                    .filter(|(last, _)| frame <= last + 1)
                    .map_or(offers, |(_, shown)| shown);
                d.insert_temp(key, (frame, shown));
                shown
            });
        }
        offers
    }

    fn library_game<'a>(
        &self,
        host: &'a Host,
        game: GameTarget,
    ) -> Option<&'a rubylight_native_api::library::Game> {
        let GameTarget::Library { app, .. } = game else {
            return None;
        };
        host.library()?.games.iter().find(|g| g.app_id == app)
    }

    /// Starts `game` as its Play does: a game that runs goes on, and another one asks first.
    pub(super) fn play_from_menu(
        &mut self,
        host: &Host,
        game: GameTarget,
        commands: &mut Vec<Command>,
    ) -> Option<Dialog> {
        if let Some(entry) = self.library_game(host, game) {
            let state = self.play_state(host, &Source::of(host), entry);
            // It opens its question itself; the menu it came from is what `dialogs` holds.
            let menu = std::mem::replace(&mut self.dialog, Dialog::None);
            self.press_play(host, entry, &state, commands);
            let question = std::mem::replace(&mut self.dialog, menu);
            return (!matches!(question, Dialog::None)).then_some(question);
        }
        let app = classic_of(host, game, &self.favourites)?.clone();
        self.start_app(host, &app, commands)
    }
}
