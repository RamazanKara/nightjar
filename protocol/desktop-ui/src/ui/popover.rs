//! A filter's or sort order's menu and the control that opens it.
//!
//! The menu belongs to the theme it opens over (`popover.*`): one step up from the page with a
//! hairline, the current row on the neutral selected fill, counts at the end in quieter ink. While it
//! is open the page behind takes no clicks, and the keyboard's or pad's focus stays inside it.

use egui::{
    Color32, Context, Id, Key, Modifiers, Order, Rect, Response, Sense, Shape, Ui, pos2, vec2,
};

use super::design_tokens as t;
use super::feedback_hook;
use super::glass;
use super::icons::{self, Icon};
use super::store_badges::{self, StoreKind};
use super::widgets::{self, Size, Tone};
use crate::theme::{
    ERROR, ON_SURFACE, ON_SURFACE_VARIANT, high_contrast, radius, regular, semibold, shade, text,
    tint,
};

/// The menu's colours in the look in use.
#[derive(Clone, Copy, Debug)]
pub struct PopoverPalette {
    pub fill: Color32,
    pub ink: Color32,
    pub ink_secondary: Color32,
    pub selected_fill: Color32,
    pub selected_ink: Color32,
    pub hover_fill: Color32,
    pub separator: Color32,
}

impl PopoverPalette {
    pub fn current() -> Self {
        let (fill, ink, ink_secondary, selected_fill, selected_ink, separator) = if high_contrast()
        {
            (
                t::HC_POPOVER_FILL,
                t::HC_POPOVER_INK,
                t::HC_POPOVER_INK_SECONDARY,
                t::HC_POPOVER_SELECTED_FILL,
                t::HC_POPOVER_SELECTED_INK,
                t::HC_COLOR_RIM,
            )
        } else {
            (
                shade::POPOVER_FILL.get(),
                *ON_SURFACE,
                *ON_SURFACE_VARIANT,
                shade::POPOVER_SELECTED_FILL.get(),
                *ON_SURFACE,
                shade::POPOVER_SEPARATOR.get(),
            )
        };
        Self {
            fill,
            ink,
            ink_secondary,
            selected_fill,
            selected_ink,
            hover_fill: tint(fill, ink, if high_contrast() { 0.18 } else { 0.06 }),
            separator,
        }
    }
}

/// Optional leading graphic on a popover trigger or item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoverLeading {
    None,
    Icon(Icon),
    Store(StoreKind),
}

/// One selectable entry of a menu.
#[derive(Clone, Debug)]
pub struct PopoverItem {
    pub id: String,
    pub label: String,
    pub count: Option<usize>,
    pub selected: bool,
    pub leading: PopoverLeading,
}

/// The trigger's icon, the gap after it, and the chevron at its end.
const TRIGGER_ICON: f32 = 18.0;
const TRIGGER_GAP: f32 = 8.0;
const TRIGGER_CHEVRON: f32 = 17.0;
/// Before the first and after the last thing on the trigger: the chevron has air of its own.
const TRIGGER_PAD: (f32, f32) = (14.0, 11.0);

/// Exact width of [`trigger`], for a header that places it from its end.
pub fn trigger_width(ui: &Ui, leading: PopoverLeading, label: &str) -> f32 {
    let words = ui
        .painter()
        .layout_no_wrap(
            label.to_owned(),
            semibold(Size::CONTROL.font),
            Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let icon = if leading == PopoverLeading::None {
        0.0
    } else {
        TRIGGER_ICON + TRIGGER_GAP
    };
    TRIGGER_PAD.0 + icon + words + TRIGGER_GAP + TRIGGER_CHEVRON + TRIGGER_PAD.1
}

fn leading_shapes(leading: PopoverLeading, at: Rect, ink: Color32) -> Vec<Shape> {
    match leading {
        PopoverLeading::None => Vec::new(),
        PopoverLeading::Icon(icon) => icons::shapes(icon, at, ink),
        PopoverLeading::Store(kind) => store_badges::glyph_shapes(at, kind, ink),
    }
}

/// The control that opens a menu: its icon, what is chosen, a chevron. `open` or `chosen` (a filter
/// that hides something) puts it on the stronger neutral fill.
pub fn trigger(
    ui: &mut Ui,
    id: Id,
    leading: PopoverLeading,
    label: &str,
    open: bool,
    chosen: bool,
) -> Response {
    let width = trigger_width(ui, leading, label);
    let (slot, _) = ui.allocate_exact_size(vec2(width, Size::CONTROL.height), Sense::hover());
    let response = ui.interact(slot, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
    let rect = glass::scaled_rect(slot, feel.scale);
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let tone = if open || chosen {
        Tone::Selected
    } else {
        Tone::Quiet
    };
    let ink = *ON_SURFACE;
    let mut shapes = Vec::new();
    tone.paint(&mut shapes, ui.ctx(), rect, r);
    widgets::paint_lift(&mut shapes, ui.ctx(), rect, r, feel.lift);
    let mut x = rect.left() + TRIGGER_PAD.0;
    let middle = rect.center().y;
    if leading != PopoverLeading::None {
        let at = Rect::from_min_size(
            pos2(x, middle - TRIGGER_ICON / 2.0),
            egui::Vec2::splat(TRIGGER_ICON),
        );
        shapes.extend(leading_shapes(leading, at, ink));
        x += TRIGGER_ICON + TRIGGER_GAP;
    }
    let words = ui
        .painter()
        .layout_no_wrap(label.to_owned(), semibold(Size::CONTROL.font), ink);
    shapes.push(Shape::galley(
        pos2(x, middle - words.size().y / 2.0),
        words,
        ink,
    ));
    let chevron = Rect::from_center_size(
        pos2(rect.right() - TRIGGER_PAD.1 - TRIGGER_CHEVRON / 2.0, middle),
        egui::Vec2::splat(TRIGGER_CHEVRON),
    );
    shapes.extend(icons::shapes(
        if open { Icon::Up } else { Icon::Down },
        chevron,
        *ON_SURFACE_VARIANT,
    ));
    if feel.focused {
        glass::focus(&mut shapes, ui.ctx(), rect, r, false);
        glass::defer_focused(ui, shapes);
    } else {
        ui.painter().extend(shapes);
    }
    if response.clicked() {
        feedback_hook::report(
            ui.ctx(),
            nightjar_policy::ui_feedback_contract::Event::Confirm,
        );
    }
    response
}

/// Renders an open menu anchored under `anchor`.
///
/// - Renders a transparent full-screen `Order::Foreground` click-absorbing `Area` behind the
///   popover card so outside clicks ONLY dismiss the popover and NEVER hit cards underneath.
/// - Traps keyboard and gamepad focus (`Up`/`Down` navigate rows; `ArrowLeft`, `ArrowRight`,
///   `Tab`, and `Shift+Tab` are consumed so focus never escapes).
/// - Returns `Some(index)` when the user selects an item, updating `*open` to `false`.
pub fn menu(
    ctx: &Context,
    id: Id,
    anchor: Rect,
    items: &[PopoverItem],
    open: &mut bool,
) -> Option<usize> {
    menu_with_danger(ctx, id, anchor, items, None, open)
}

/// [`menu`] whose entry `danger` can't be taken back: it stands in the error colour.
pub fn menu_with_danger(
    ctx: &Context,
    id: Id,
    anchor: Rect,
    items: &[PopoverItem],
    danger: Option<usize>,
    open: &mut bool,
) -> Option<usize> {
    if !*open || items.is_empty() {
        return None;
    }
    let palette = PopoverPalette::current();
    let screen = ctx.content_rect();
    let row_h = widgets::MENU_ROW_H;
    let row_gap = 2.0;
    // The rows' corners follow the menu's.
    let pad = t::RADIUS_GROUP - t::RADIUS_CONTROL;
    let width = anchor.width().max(264.0).min(screen.width() - 24.0);
    let max_h = (screen.height() - 48.0).max(row_h * 3.0);
    let content_h =
        items.len() as f32 * row_h + (items.len().saturating_sub(1) as f32) * row_gap + pad * 2.0;
    let height = content_h.min(max_h);

    // Inside the screen's safe area (a TV's overscan) as the pages are.
    let safe = super::safe_area::safe_area(ctx);
    let (left, right) = (
        super::frame::side_clear(ctx, safe.left),
        super::frame::side_clear(ctx, safe.right),
    );
    let (left, right) = (
        screen.left() + left.max(12.0),
        screen.right() - right.max(12.0),
    );
    let bottom = screen.bottom() - safe.bottom.max(12.0);
    let x = anchor.left().clamp(left, (right - width).max(left));
    let below_y = anchor.bottom() + 8.0;
    let y = if below_y + height <= bottom {
        below_y
    } else {
        (anchor.top() - height - 8.0).max(screen.top() + safe.top + 12.0)
    };
    let popup_rect = Rect::from_min_size(pos2(x, y), vec2(width, height));

    let init_id = id.with("init-focus");
    let last_focus_id = id.with("last-focus");
    let needs_init = ctx.data(|d| !d.get_temp::<bool>(init_id).unwrap_or(false));
    let item_ids: Vec<Id> = items
        .iter()
        .enumerate()
        .map(|(i, item)| id.with(("row", i, &item.id)))
        .collect();

    if needs_init {
        let focus_idx = items.iter().position(|it| it.selected).unwrap_or(0);
        ctx.memory_mut(|m| m.request_focus(item_ids[focus_idx]));
        ctx.data_mut(|d| {
            d.insert_temp(init_id, true);
            d.remove::<Id>(last_focus_id);
        });
    }

    // Escape dismisses cleanly and returns focus to trigger.
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<bool>(init_id);
            d.remove::<Id>(last_focus_id);
        });
        ctx.memory_mut(|m| m.request_focus(id));
        feedback_hook::report(ctx, nightjar_policy::ui_feedback_contract::Event::Back);
        return None;
    }

    // Consume horizontal & Tab navigation so D-pad/keyboard focus stays strictly trapped inside.
    let trapped_nav = ctx.input_mut(|i| {
        let mut ate = false;
        ate |= i.consume_key(Modifiers::NONE, Key::ArrowLeft);
        ate |= i.consume_key(Modifiers::NONE, Key::ArrowRight);
        ate |= i.consume_key(Modifiers::NONE, Key::Tab);
        ate |= i.consume_key(Modifiers::SHIFT, Key::Tab);
        ate
    });

    // Intercept Up / Down inside the popover so keyboard & gamepad stay strictly within the menu.
    let focused_idx = ctx
        .memory(|m| m.focused())
        .and_then(|f| item_ids.iter().position(|candidate| *candidate == f));
    let cur_idx =
        focused_idx.unwrap_or_else(|| items.iter().position(|it| it.selected).unwrap_or(0));
    if focused_idx.is_none() || trapped_nav {
        ctx.memory_mut(|m| {
            m.request_focus(item_ids[cur_idx]);
            m.move_focus(egui::FocusDirection::None);
        });
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
        let next = (cur_idx + 1) % item_ids.len();
        // The list moves the focus itself: egui's own move on the same key would go one further.
        ctx.memory_mut(|m| {
            m.request_focus(item_ids[next]);
            m.move_focus(egui::FocusDirection::None);
        });
        feedback_hook::report(ctx, nightjar_policy::ui_feedback_contract::Event::FocusTick);
    } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
        let prev = if cur_idx == 0 {
            item_ids.len() - 1
        } else {
            cur_idx - 1
        };
        ctx.memory_mut(|m| {
            m.request_focus(item_ids[prev]);
            m.move_focus(egui::FocusDirection::None);
        });
        feedback_hook::report(ctx, nightjar_policy::ui_feedback_contract::Event::FocusTick);
    }

    // Transparent full-screen foreground backdrop absorbs outside clicks so cards behind the
    // popover NEVER receive click-through events.
    let backdrop_resp = egui::Area::new(id.with("backdrop"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .constrain(false)
        .interactable(true)
        .show(ctx, |ui| {
            let catch = ui.allocate_rect(screen, Sense::click());
            catch.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    true,
                    crate::strings::tr("Close menu"),
                )
            });
            catch
        })
        .inner;

    let mut chosen = None;
    let area = egui::Area::new(id.with("area"))
        .order(Order::Foreground)
        .fixed_pos(popup_rect.min)
        .constrain(false)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(popup_rect.size());
            ui.set_max_size(popup_rect.size());
            let r = crate::theme::plugin_metrics::surface(t::RADIUS_GROUP);
            let mut bg = Vec::new();
            glass::solid(&mut bg, ui.ctx(), popup_rect, r, palette.fill);
            let edge = if high_contrast() { 2.0 } else { 1.0 };
            glass::rim(&mut bg, ui.ctx(), popup_rect, r, edge, &|_| {
                palette.separator
            });
            ui.painter().extend(bg);

            let inner = popup_rect.shrink(pad);
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                let prev_focus = ui.ctx().data(|d| d.get_temp::<Id>(last_focus_id));
                let mut focused_now = None;
                egui::ScrollArea::vertical()
                    .id_salt(id.with("scroll"))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = row_gap;
                        for (idx, item) in items.iter().enumerate() {
                            let row_w = ui.available_width();
                            let (row_rect, _) =
                                ui.allocate_exact_size(vec2(row_w, row_h), Sense::hover());
                            let row_id = item_ids[idx];
                            let resp = ui.interact(row_rect, row_id, Sense::click());
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::Button,
                                    true,
                                    item.selected,
                                    item.label.clone(),
                                )
                            });
                            let focused = resp.has_focus();
                            if focused {
                                focused_now = Some(row_id);
                                if prev_focus != Some(row_id) {
                                    resp.scroll_to_me(None);
                                }
                            }
                            let hovered = resp.hovered();
                            let fill = if item.selected {
                                Some(palette.selected_fill)
                            } else if hovered || focused {
                                Some(palette.hover_fill)
                            } else {
                                None
                            };
                            if let Some(fill) = fill {
                                ui.painter().rect_filled(
                                    row_rect,
                                    crate::theme::plugin_metrics::control_u8(radius::CONTROL),
                                    fill,
                                );
                            }
                            if focused {
                                widgets::focus_ring_inside(
                                    ui.painter(),
                                    row_rect,
                                    crate::theme::plugin_metrics::control_u8(radius::CONTROL),
                                );
                            }
                            let (ink, count_ink) = if item.selected && high_contrast() {
                                (palette.selected_ink, palette.selected_ink)
                            } else if danger == Some(idx) {
                                (*ERROR, palette.ink_secondary)
                            } else {
                                (palette.ink, palette.ink_secondary)
                            };
                            let mut cursor_x = row_rect.left() + 12.0;
                            if item.leading != PopoverLeading::None {
                                let at = Rect::from_min_size(
                                    pos2(cursor_x, row_rect.center().y - 9.0),
                                    vec2(18.0, 18.0),
                                );
                                ui.painter().extend(leading_shapes(item.leading, at, ink));
                                cursor_x += 28.0;
                            }

                            let right_pad = 12.0;
                            let count_w = if let Some(n) = item.count {
                                let g = ui.painter().layout_no_wrap(
                                    n.to_string(),
                                    regular(text::LABEL),
                                    count_ink,
                                );
                                let w = g.size().x;
                                ui.painter().galley(
                                    pos2(
                                        row_rect.right() - right_pad - w,
                                        row_rect.center().y - g.size().y / 2.0,
                                    ),
                                    g,
                                    count_ink,
                                );
                                w + 12.0
                            } else {
                                0.0
                            };

                            let label_font = semibold(text::CONTROL);
                            let max_label_w =
                                (row_rect.right() - right_pad - count_w - cursor_x).max(40.0);
                            let mut job = egui::text::LayoutJob::single_section(
                                item.label.clone(),
                                egui::TextFormat::simple(label_font, ink),
                            );
                            job.wrap = egui::text::TextWrapping {
                                max_width: max_label_w,
                                max_rows: 1,
                                break_anywhere: true,
                                overflow_character: Some('…'),
                            };
                            let galley = ui.painter().layout_job(job);
                            ui.painter().galley(
                                pos2(cursor_x, row_rect.center().y - galley.size().y / 2.0),
                                galley,
                                ink,
                            );

                            let activated = resp.clicked()
                                || (focused
                                    && ctx.input_mut(|i| {
                                        i.consume_key(Modifiers::NONE, Key::Enter)
                                            || i.consume_key(Modifiers::NONE, Key::Space)
                                    }));
                            if activated {
                                chosen = Some(idx);
                            }
                        }
                    });
                ui.ctx().data_mut(|d| {
                    if let Some(fid) = focused_now {
                        d.insert_temp(last_focus_id, fid);
                    } else {
                        d.remove::<Id>(last_focus_id);
                    }
                });
            });
        });

    // Keep the popover card strictly above its transparent click-absorbing backdrop.
    ctx.move_to_top(area.response.layer_id);

    if chosen.is_some() {
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<bool>(init_id);
            d.remove::<Id>(last_focus_id);
        });
        ctx.memory_mut(|m| m.request_focus(id));
        feedback_hook::report(ctx, nightjar_policy::ui_feedback_contract::Event::Confirm);
        return chosen;
    }

    // Outside click caught by the foreground backdrop dismisses without passing through.
    if backdrop_resp.clicked() || backdrop_resp.secondary_clicked() {
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<bool>(init_id);
            d.remove::<Id>(last_focus_id);
        });
        ctx.memory_mut(|m| m.request_focus(id));
    }

    None
}

/// Resets cached popover focus initialization when closing programmatically.
pub fn reset_focus_state(ctx: &Context, id: Id) {
    ctx.data_mut(|d| {
        d.remove::<bool>(id.with("init-focus"));
        d.remove::<Id>(id.with("last-focus"));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_and_down_move_one_line_at_a_time() {
        let ctx = Context::default();
        crate::theme::own_palette();
        crate::theme::apply(&ctx);
        let id = Id::unique("test-step-popover");
        let items: Vec<PopoverItem> = (0..6)
            .map(|i| PopoverItem {
                id: format!("item-{i}"),
                label: format!("Item {i}"),
                count: None,
                selected: i == 0,
                leading: PopoverLeading::None,
            })
            .collect();
        let anchor = Rect::from_min_size(pos2(20.0, 20.0), vec2(180.0, 32.0));
        let mut open = true;
        let mut frame = |key: Option<Key>| {
            let events = key.map(|key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
                events: events.into_iter().collect(),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let _ = menu(ui.ctx(), id, anchor, &items, &mut open);
            })
            .textures_delta
            .clear();
            ctx.memory(|m| m.focused())
        };
        let row = |i: usize| Some(id.with(("row", i, &format!("item-{i}"))));
        frame(None);
        assert_eq!(frame(None), row(0));
        for (key, at) in [
            (Key::ArrowDown, 1),
            (Key::ArrowDown, 2),
            (Key::ArrowDown, 3),
            (Key::ArrowUp, 2),
        ] {
            frame(Some(key));
            assert_eq!(frame(None), row(at), "{key:?}");
        }
    }

    #[test]
    fn wheel_scroll_is_not_snapped_back_while_focus_remains_unchanged() {
        let ctx = Context::default();
        crate::theme::own_palette();
        crate::theme::apply(&ctx);
        let id = Id::unique("test-scroll-popover");
        let items: Vec<PopoverItem> = (0..30)
            .map(|i| PopoverItem {
                id: format!("item-{i}"),
                label: format!("Item {i}"),
                count: None,
                selected: i == 0,
                leading: PopoverLeading::None,
            })
            .collect();
        let anchor = Rect::from_min_size(pos2(20.0, 20.0), vec2(180.0, 32.0));
        let mut open = true;
        let run = |raw: egui::RawInput, open: &mut bool| {
            let mut out = ctx.run_ui(raw, |ui| {
                let _ = menu(ui.ctx(), id, anchor, &items, open);
            });
            out.textures_delta.clear();
        };
        let base_input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
            ..Default::default()
        };

        // Initial frames establish focus on item 0.
        run(base_input(), &mut open);
        run(base_input(), &mut open);
        let row0_id = id.with(("row", 0usize, &"item-0".to_owned()));
        let row25_id = id.with(("row", 25usize, &"item-25".to_owned()));
        let row_top = |rid: Id| ctx.read_response(rid).map(|r| r.rect.top());
        let top_initial = row_top(row0_id).expect("row 0 laid out");

        // Scroll downward over the open popup with mouse wheel while focus stays on row 0.
        let mut wheel = base_input();
        wheel
            .events
            .push(egui::Event::PointerMoved(pos2(100.0, 150.0)));
        wheel.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        run(wheel, &mut open);
        run(base_input(), &mut open);
        run(base_input(), &mut open);
        let top_after_wheel = row_top(row0_id).expect("row 0 top after wheel");
        assert!(
            top_after_wheel < top_initial - 20.0,
            "expected wheel scroll to keep list scrolled up ({top_after_wheel} vs {top_initial})"
        );

        // Moving keyboard focus to another row still scrolls to keep the focused row visible.
        ctx.memory_mut(|m| m.request_focus(row25_id));
        run(base_input(), &mut open);
        run(base_input(), &mut open);
        let top_after_jump = row_top(row0_id).expect("row 0 top after focus jump");
        assert!(
            top_after_jump < top_after_wheel - 20.0,
            "moving focus to row 25 should scroll further ({top_after_jump} vs {top_after_wheel})"
        );
    }
}
