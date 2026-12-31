//! Pure `egui` focus-scrolling and synthetic key-tap helpers shared by `nightjar-desktop-ui`
//! and `nightjar-desktop::gui`.

use egui::{Event, Key, Modifiers};

/// A synthetic key press and release, for gamepad navigation.
pub fn tap(key: Key) -> [Event; 2] {
    let event = |pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    [event(true), event(false)]
}

/// Scrolls the enclosing scroll area to the keyboard-focused widget when focus moves. egui
/// does not do this itself, so on a gamepad the stream menu's lower rows took focus out of sight.
/// Call it first in the scroll area's content, with the id it returned last time.
pub fn follow_focus(ui: &mut egui::Ui, last: &mut Option<egui::Id>) {
    follow_focus_inset(ui, last, 0.0);
}

/// [`follow_focus`] for content that scrolls beneath chrome: the widget comes to rest `top_inset`
/// below the area's top edge.
fn follow_focus_inset(ui: &mut egui::Ui, last: &mut Option<egui::Id>, top_inset: f32) {
    let focused = ui.ctx().memory(|m| m.focused());
    if focused == *last {
        return;
    }
    *last = focused;
    if let Some(response) = focused.and_then(|id| ui.ctx().read_response(id))
        && holds(ui, &response)
    {
        scroll_into_view(ui, response.rect, top_inset);
    }
}

/// Scrolls just as far as `rect` needs to stand whole in the enclosing scroll area, `top_inset` below its
/// top edge.
pub fn scroll_into_view(ui: &egui::Ui, rect: egui::Rect, top_inset: f32) {
    // Clear of the screen's bottom safe area too (a TV's overscan, a phone's home indicator),
    // or the bottom fade above controller/TV button hints, so the focus ring and labels stay clear.
    let safe = crate::ui::safe_area::safe_area(ui.ctx()).bottom;
    let below = if safe > 0.0 && crate::ui::frame::foot(ui.ctx()) == 0.0 {
        safe + 16.0
    } else {
        crate::ui::frame::focus_foot(ui.ctx())
    };
    ui.scroll_to_rect(
        rect.with_min_y(rect.top() - top_inset)
            .with_max_y(rect.bottom() + below),
        None,
    );
}

fn holds(ui: &egui::Ui, response: &egui::Response) -> bool {
    if response.layer_id != ui.layer_id() || crate::ui::frame::in_dock(ui.ctx(), response.rect) {
        return false;
    }
    if response.interact_rect.is_positive() {
        return ui.clip_rect().contains_rect(response.interact_rect);
    }
    let (rect, content) = (response.rect, ui.max_rect());
    content.x_range().contains(rect.center().x) && rect.center().y >= content.top()
}

/// [`follow_focus`] for a scroll area whose content passes beneath `top_inset` points of chrome,
/// without a place of its own for the last focus: egui's memory keeps it under `area`, the scroll
/// area's id salt. Call it first in the scroll area's content.
pub fn follow_focus_under(
    ui: &mut egui::Ui,
    area: impl std::hash::Hash + std::fmt::Debug,
    top_inset: f32,
) {
    let key = egui::Id::unique(("follow-focus", area));
    let mut last = ui.data(|d| d.get_temp::<Option<egui::Id>>(key)).flatten();
    if focus_is_apart(ui) {
        last = ui.memory(|m| m.focused());
    } else {
        follow_focus_inset(ui, &mut last, top_inset);
    }
    ui.data_mut(|d| d.insert_temp(key, last));
}

/// The part of a page that scrolls by itself, and the frame it was last drawn in.
#[derive(Clone, Copy)]
struct Apart(egui::Rect, u64);

/// [`follow_focus_under`] for a part of a page with a scroll of its own: the page around it leaves the
/// focus in there alone.
pub fn follow_focus_apart(
    ui: &mut egui::Ui,
    area: impl std::hash::Hash + std::fmt::Debug,
    top_inset: f32,
) {
    // Its own width: a vertical scroll area clips only its top and bottom.
    let own = ui.max_rect();
    let apart = Apart(own, ui.ctx().cumulative_frame_nr());
    ui.data_mut(|d| d.insert_temp(egui::Id::NULL, apart));
    let key = egui::Id::unique(("follow-focus", area));
    let mut last = ui.data(|d| d.get_temp::<Option<egui::Id>>(key)).flatten();
    let focused = ui.memory(|m| m.focused());
    let beside = focused
        .and_then(|id| ui.ctx().read_response(id))
        .is_some_and(|r| !own.x_range().contains(r.rect.center().x));
    if beside {
        last = focused;
    } else {
        follow_focus_inset(ui, &mut last, top_inset);
    }
    ui.data_mut(|d| d.insert_temp(key, last));
}

fn focus_is_apart(ui: &egui::Ui) -> bool {
    let Some(Apart(area, frame)) = ui.data(|d| d.get_temp::<Apart>(egui::Id::NULL)) else {
        return false;
    };
    frame + 1 >= ui.ctx().cumulative_frame_nr()
        && ui
            .memory(|m| m.focused())
            .and_then(|id| ui.ctx().read_response(id))
            .is_some_and(|r| {
                r.layer_id == ui.layer_id() && area.x_range().contains(r.rect.center().x)
            })
}

/// Whether Text and button size is Auto, kept in egui's memory by the launcher for the passes that
/// run without it.
#[derive(Clone, Copy, Default)]
pub struct AutoZoom(pub bool);

#[derive(Clone, Copy, Default)]
struct Unseen(bool);

/// Says whether nobody sees the launcher move: another window has the focus or covers this one. It then draws
/// no further frames for what only moves, so a picture that comes in has to be whole at once or stays pale.
pub fn set_unseen(ctx: &egui::Context, unseen: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, Unseen(unseen)));
}

/// What [`set_unseen`] said last.
pub fn unseen(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Unseen>(egui::Id::NULL))
        .is_some_and(|u| u.0)
}

/// The arrows on a TV, as a TV's focus engine moves them: Left and Right go along the row only;
/// Up and Down take the column first, the nearest of it, else the nearest anything that way, with
/// no cone to fall outside of. egui's own move takes the nearest in a 90° cone, so a near item up and to
/// the side beats one across the row (Back to the page's own controls went to the top bar), and a
/// top bar outside the cone is not reached at all (Help's chips). Called after the page, with the
/// focus `before` it: a page or widget that moved focus itself, or uses the arrows itself (a text
/// field, a slider: they drag), keeps its own way.
/// Returns the page item at which Down ran out of rows. A TV trial can then
/// move to its fixed confirmation bar without competing with any page control.
pub fn tv_focus(ctx: &egui::Context, before: Option<egui::Id>) -> Option<egui::Id> {
    let current = before?;
    // What had focus before `current`: going back the way focus came returns to it, as a TV's
    // focus engine remembers (Up from a wide card under Play and Favourite goes back to Play).
    let trail_id = egui::Id::unique("tv-focus-trail");
    let (was, came_from) = ctx
        .data(|d| d.get_temp::<(egui::Id, Option<egui::Id>)>(trail_id))
        .unwrap_or((current, None));
    let came_from = if was == current { came_from } else { Some(was) };
    ctx.data_mut(|d| d.insert_temp(trail_id, (current, came_from)));
    if ctx.memory(|m| m.focused()) != Some(current) || ctx.text_edit_focused() {
        return None;
    }
    let direction = ctx.input(|i| {
        i.events.iter().find_map(|event| match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => match key {
                Key::ArrowUp => Some(egui::Vec2::UP),
                Key::ArrowDown => Some(egui::Vec2::DOWN),
                Key::ArrowLeft => Some(egui::Vec2::LEFT),
                Key::ArrowRight => Some(egui::Vec2::RIGHT),
                _ => None,
            },
            _ => None,
        })
    });
    let direction = direction?;
    let widgets: Vec<egui::WidgetRect> = ctx.viewport(|v| {
        v.prev_pass
            .widgets
            .layers()
            .flat_map(|(_, layer)| layer.iter().copied())
            .collect()
    });
    let from = widgets.iter().find(|w| w.id == current).copied()?;
    if from.sense.senses_drag() {
        return None;
    }
    // In a menu or dialog (Foreground and above) focus stays in it; elsewhere the page and the
    // chrome over it.
    let own_layer = from.layer_id.order >= egui::Order::Foreground;
    let candidates: Vec<(egui::Id, egui::Rect)> = ctx.memory(|m| {
        widgets
            .iter()
            .filter(|w| {
                w.id != current
                    && w.enabled
                    && w.visible
                    && w.sense.is_focusable()
                    && w.rect.is_positive()
            })
            .filter(|w| {
                if own_layer {
                    w.layer_id == from.layer_id
                } else {
                    w.layer_id.order <= egui::Order::Middle
                }
            })
            // Nothing of the page is above the bar over it: what is there has scrolled out of sight.
            .filter(|w| {
                from.layer_id.order <= w.layer_id.order
                    || direction != egui::Vec2::UP
                    || w.rect.center().y > from.rect.center().y
            })
            .filter(|w| m.allows_interaction(w.layer_id))
            .map(|w| (w.id, w.rect))
            .collect()
    });
    let back = came_from.and_then(|id| candidates.iter().find(|(c, _)| *c == id).copied());
    let target = tv_pick(from.rect, direction, &candidates, back);
    ctx.memory_mut(|m| {
        if let Some(target) = target {
            m.request_focus(target);
        }
        // egui's own pick (end of the pass) would undo this one, or leave the row where this
        // one stays.
        m.move_focus(egui::FocusDirection::None);
    });
    (!own_layer && direction == egui::Vec2::DOWN && target.is_none()).then_some(current)
}

/// The item `direction` of `from` a TV moves to (see [`tv_focus`]).
fn tv_pick(
    from: egui::Rect,
    direction: egui::Vec2,
    candidates: &[(egui::Id, egui::Rect)],
    back: Option<(egui::Id, egui::Rect)>,
) -> Option<egui::Id> {
    let horizontal = direction.x != 0.0;
    let best = candidates
        .iter()
        .filter_map(|(id, rect)| {
            let ahead = (rect.center() - from.center()).dot(direction);
            // Past the middle and the far edge: not an item beside it that merely overlaps.
            let past = if horizontal {
                if direction.x > 0.0 {
                    rect.max.x > from.max.x
                } else {
                    rect.min.x < from.min.x
                }
            } else if direction.y > 0.0 {
                rect.max.y > from.max.y
            } else {
                rect.min.y < from.min.y
            };
            if ahead <= 1.0 || !past {
                return None;
            }
            let (gap, beam, across) = if horizontal {
                let gap = if direction.x > 0.0 {
                    rect.min.x - from.max.x
                } else {
                    from.min.x - rect.max.x
                };
                (
                    gap.max(0.0),
                    rect.y_range().intersection(from.y_range()).span() > 0.0,
                    (rect.center().y - from.center().y).abs(),
                )
            } else {
                let gap = if direction.y > 0.0 {
                    rect.min.y - from.max.y
                } else {
                    from.min.y - rect.max.y
                };
                (
                    gap.max(0.0),
                    rect.x_range().intersection(from.x_range()).span() > 0.0,
                    (rect.center().x - from.center().x).abs(),
                )
            };
            // Left and Right keep to the row, as a TV's focus engine does: at the end of a row they
            // stay, rather than leave for the top bar or a row above.
            if horizontal && !beam {
                return None;
            }
            let score = if beam { gap } else { gap + 2.0 * across };
            Some((!beam, score, across, *id))
        })
        .min_by(|a, b| {
            (a.0, a.1, a.2)
                .partial_cmp(&(b.0, b.1, b.2))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    // Where focus came from wins over another on the same row or column, as near or nearer.
    match (best, back) {
        (Some((false, gap, _, _)), Some((id, rect)))
            if tv_pick(from, direction, &[(id, rect)], None) == Some(id) =>
        {
            let back_gap = if horizontal {
                (if direction.x > 0.0 {
                    rect.min.x - from.max.x
                } else {
                    from.min.x - rect.max.x
                })
                .max(0.0)
            } else {
                (if direction.y > 0.0 {
                    rect.min.y - from.max.y
                } else {
                    from.min.y - rect.max.y
                })
                .max(0.0)
            };
            let in_beam = if horizontal {
                rect.y_range().intersection(from.y_range()).span() > 0.0
            } else {
                rect.x_range().intersection(from.x_range()).span() > 0.0
            };
            if in_beam && back_gap <= gap + 1.0 {
                Some(id)
            } else {
                best.map(|b| b.3)
            }
        }
        _ => best.map(|b| b.3),
    }
}

#[cfg(test)]
mod tv_focus_tests {
    use super::tv_pick;
    use egui::{Id, Rect, Vec2, pos2, vec2};

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    #[test]
    fn right_takes_the_row_before_a_nearer_item_up_and_to_the_side() {
        // Back at the page's left, the top bar's first tab just above and right, the page's own
        // filters far right on Back's row.
        let back = r(48.0, 118.0, 44.0, 44.0);
        let tab = (Id::unique("home"), r(185.0, 50.0, 110.0, 48.0));
        let filters = (Id::unique("filters"), r(592.0, 121.0, 150.0, 38.0));
        assert_eq!(
            tv_pick(back, Vec2::RIGHT, &[tab, filters], None),
            Some(Id::unique("filters"))
        );
    }

    #[test]
    fn right_from_the_last_item_of_a_row_stays() {
        // A PC's only game, the top bar above it and the page's own buttons far right above.
        let tile = r(37.0, 165.0, 183.0, 265.0);
        let home = (Id::unique("home"), r(190.0, 50.0, 90.0, 48.0));
        let refresh = (Id::unique("refresh"), r(865.0, 117.0, 46.0, 46.0));
        assert_eq!(tv_pick(tile, Vec2::RIGHT, &[home, refresh], None), None);
    }

    #[test]
    fn up_reaches_a_bar_outside_a_45_degree_cone() {
        // Help's first chip, under the brand; the top bar's tabs start right of it.
        let chip = r(41.0, 118.0, 140.0, 34.0);
        let home = (Id::unique("home"), r(185.0, 50.0, 110.0, 48.0));
        assert_eq!(
            tv_pick(chip, Vec2::UP, &[home], None),
            Some(Id::unique("home"))
        );
    }

    #[test]
    fn down_takes_the_column_and_nothing_behind() {
        let play = r(48.0, 264.0, 175.0, 48.0);
        let below = (Id::unique("pc"), r(48.0, 448.0, 420.0, 80.0));
        let side = (Id::unique("all"), r(760.0, 335.0, 90.0, 40.0));
        let above = (Id::unique("tab"), r(185.0, 50.0, 110.0, 48.0));
        assert_eq!(
            tv_pick(play, Vec2::DOWN, &[below, side, above], None),
            Some(Id::unique("pc"))
        );
        assert_eq!(tv_pick(play, Vec2::UP, &[below, side], None), None);
    }

    #[test]
    fn up_returns_to_where_focus_came_from() {
        // Home's PC card under Play and Favourite: Up goes to Play when Down came from it.
        let card = r(48.0, 448.0, 420.0, 80.0);
        let play = (Id::unique("play"), r(48.0, 264.0, 175.0, 48.0));
        let star = (Id::unique("star"), r(238.0, 264.0, 48.0, 48.0));
        assert_eq!(
            tv_pick(card, Vec2::UP, &[play, star], Some(play)),
            Some(Id::unique("play"))
        );
        assert_eq!(
            tv_pick(card, Vec2::UP, &[play, star], None),
            Some(Id::unique("star"))
        );
    }
}
