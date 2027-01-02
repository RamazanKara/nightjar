//! Home's shelves: covers side by side that run off the window's edges, under a heading that leads to all
//! of them.

use super::*;
use nightjar_policy::plugin::PLAIN_HEAD;

/// Between two shelves.
const SHELF_GAP: f32 = 32.0;
/// A heading is this high to press and stands closer to what is above it: its words are 12 over the covers.
pub(super) const HEAD_H: f32 = t::SIZE_TOUCH_MIN;
const HEAD_RISE: f32 = 12.0;
/// How far a heading's press reaches past its words at the start and the end.
const HEAD_PAD: f32 = 10.0;
/// Between the focus ring of a heading or its button and the covers right under them.
const RING_AIR: f32 = 5.0;

/// What a shelf's heading says and opens.
pub(super) struct Heading<'a> {
    /// Its focus key, after `heading:`.
    pub key: &'a str,
    pub name: &'a str,
    pub count: usize,
    /// The part of the library All games opens with.
    pub filter: console::LibraryFilter,
    /// What a screen reader says: whose games it opens, and how many.
    pub said: String,
    /// Home's own view (its layout, order and cover size) is set from this one.
    pub view: bool,
    /// Only its name: nothing to press, and no stop for the focus.
    pub plain: bool,
}

/// How wide a cover on a shelf is, before the player's own size for covers.
pub(in crate::ui) fn cover_width(ctx: &egui::Context) -> f32 {
    let height = ctx.content_rect().height();
    match Form::of(ctx) {
        Form::Phone => 128.0,
        // More picture in a taller window, not only more covers.
        Form::Desktop => (152.0 * height / 800.0).clamp(152.0, 176.0).round(),
        // With its names under it the first shelf ends above the button hints.
        Form::Handheld => (98.0 * height / 540.0).clamp(LOW_COVER, 116.0).round(),
        Form::Tv => (110.0 * height / 540.0).clamp(96.0, 160.0).round(),
    }
}

/// The least a handheld's cover gets for its shelf to fit under the stage.
pub(super) const LOW_COVER: f32 = 84.0;

/// Height left on a low screen for the stage and covers together. Always allow both caption lines so
/// starting a game or moving focus between covers cannot shift the shelf.
pub(super) fn low_room(ctx: &egui::Context) -> Option<f32> {
    let end = match Form::of(ctx) {
        Form::Tv if frame::hints_at(ctx).is_some() => {
            frame::page_rect(ctx).height() - frame::NAMES_AIR
        }
        Form::Handheld => frame::over_hints(ctx),
        _ => return None,
    };
    let heading = shelf_gap(ctx, true) + HEAD_H;
    let captions = Caption { lines: 2 }.height();
    Some(end - heading - captions)
}

/// The air over a shelf's heading: less under a stage, whose foot is air already.
pub(super) fn shelf_gap(ctx: &egui::Context, under_stage: bool) -> f32 {
    let gap = match (under_stage, crate::ui::stage::is_upright(ctx)) {
        (false, _) => SHELF_GAP,
        (true, true) => 32.0,
        (true, false) => 8.0,
    };
    gap - HEAD_RISE
}

/// The air that puts what comes next under the window while the page is at its top, so no covers look in at its foot.
pub(super) fn below_the_window(ui: &Ui) -> f32 {
    let down = ui.cursor().top() - ui.max_rect().top();
    ui.ctx().content_rect().height() - down
}

/// Between the covers of a shelf.
pub(super) fn gap() -> f32 {
    crate::theme::plugin::active().map_or(POSTER_GAP, |p| (POSTER_GAP * p.spacing).round())
}

/// Covers `width` wide side by side from the page's start side, running off the window at both ends. Only
/// what is on screen, its neighbours (where the focus goes next) and `pinned` ones are drawn. Returns the
/// room it took, and which cover stands first at the start side.
pub(super) fn row_of_covers(
    ui: &mut Ui,
    id: Id,
    (count, lines): (usize, usize),
    (width, caption): (f32, Caption),
    gap: f32,
    pinned: &[usize],
    mut draw: impl FnMut(&mut Ui, usize),
) -> (Rect, usize) {
    let cover = caption.cover(width);
    let size = vec2(width, cover + caption.height());
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let page = ui.available_rect_before_wrap();
    let (left, right) = (page.left() - screen.left(), screen.right() - page.right());
    let row = Rect::from_min_max(
        pos2(screen.left(), page.top()),
        pos2(
            screen.right(),
            page.top() + lines as f32 * (size.y + gap) - gap,
        ),
    );
    let step = size.x + gap;
    let length = left + right + (count.div_ceil(lines) as f32 * step - gap).max(0.0);
    let jump_id = id.with("jump");
    let mut inside = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(row)
            .layout(Layout::top_down(Align::Min)),
    );
    // What egui keeps between something it scrolls to and the area's edge: the page's margin.
    inside.spacing_mut().item_spacing = vec2(left.max(right), 0.0);
    let out = egui::ScrollArea::horizontal()
        .id_salt("covers")
        .auto_shrink(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut inside, |ui| {
            if let Some(by) = ui.data_mut(|d| d.remove_temp::<f32>(jump_id)) {
                ui.scroll_with_delta(vec2(-by, 0.0));
            }
            let (_, all) = ui.allocate_space(vec2(length, row.height()));
            let clip = ui.clip_rect();
            // Visit only visible columns and their neighbours, plus focus targets.
            // Keep the original order, including for off-screen accessibility nodes.
            let origin = all.left() + left;
            let start = (((clip.left() - origin) / step).floor() as usize).saturating_sub(2);
            let stop = ((clip.right() - origin) / step).ceil() as usize + 2;
            let start = (start * lines).min(count);
            let stop = (stop * lines).min(count);
            let before = pinned.iter().copied().take_while(|&n| n < start);
            let after = pinned.iter().copied().filter(|&n| n >= stop && n < count);
            for n in before.chain(start..stop).chain(after) {
                let (column, line) = ((n / lines) as f32, (n % lines) as f32);
                let at = pos2(
                    all.left() + left + column * step,
                    all.top() + line * (size.y + gap),
                );
                let slot = Rect::from_min_size(at, size);
                let near = slot.right() + step >= clip.left() && slot.left() - step <= clip.right();
                if near || pinned.contains(&n) {
                    let mut child = ui.new_child(
                        UiBuilder::new()
                            .id_salt(("cover", n))
                            .max_rect(slot)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    draw(&mut child, n);
                }
            }
        });
    crate::ui::coast::note_row(ui, &out);
    ui.advance_cursor_after_rect(Rect::from_min_max(
        page.min,
        pos2(page.right(), row.bottom()),
    ));
    let end = (out.content_size.x - out.inner_rect.width()).max(0.0);
    let offset = out.state.clamped_offset().x;
    let cover = row.with_max_y(row.bottom() - size.y + cover);
    let by = (row.width() - left - right - step).max(step);
    for (forward, more) in [(false, offset > 1.0), (true, offset < end - 1.0)] {
        if more && pager(ui, jump_id, cover, forward) {
            let by = if forward { by } else { -by };
            ui.data_mut(|d| d.insert_temp(jump_id, by));
            ctx.request_repaint();
        }
    }
    // A few points under the edge are still whole to the eye. A phone can have room for less than two: there it is the
    // nearest to the start.
    let whole = ((offset - 4.0) / step).ceil().max(0.0);
    let shows = left + whole * step + size.x - offset <= row.width() + 4.0;
    let first = if shows {
        whole
    } else {
        (offset / step).round()
    };
    (row, (first as usize * lines).min(count.saturating_sub(1)))
}

/// The button that pages a shelf for a mouse, whose wheel moves the page: at the edge the covers run off,
/// while the pointer is over them. The focus and a finger move the shelf themselves.
fn pager(ui: &mut Ui, id: Id, covers: Rect, forward: bool) -> bool {
    const SIDE: f32 = 44.0;
    if safe_area::is_touch_device(ui.ctx()) || !ui.rect_contains_pointer(covers) {
        return false;
    }
    let x = if forward {
        covers.right() - 12.0 - SIDE / 2.0
    } else {
        covers.left() + 12.0 + SIDE / 2.0
    };
    let rect = Rect::from_center_size(pos2(x, covers.center().y), Vec2::splat(SIDE));
    let response = ui
        .interact(rect, id.with(forward), Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let ctx = ui.ctx();
    let feel = glass::feel(ctx, &response, 1.0, 1.0);
    let rect = glass::scaled_rect(rect, feel.scale);
    let mut shapes = Vec::new();
    glass::surface(
        &mut shapes,
        ctx,
        rect,
        crate::theme::plugin_metrics::control(t::RADIUS_CONTROL),
        glass::Material::Menu,
    );
    paint_lift(
        &mut shapes,
        ctx,
        rect,
        // The arrow stands on the page as a menu does.
        crate::theme::plugin::corner(t::RADIUS_CONTROL),
        feel.lift,
    );
    let icon = if forward { Icon::Right } else { Icon::Back };
    let glyph = Rect::from_center_size(rect.center(), Vec2::splat(20.0));
    shapes.extend(icons::shapes(icon, glyph, *ON_SURFACE));
    ui.painter().extend(shapes);
    response.clicked()
}

/// The button at `rect` when it is `drawn`. One that is not takes no pointer, or a click beside a TV's button
/// hints would open what nobody sees. The focus still finds it there, and is what draws it.
fn button_place(ui: &Ui, rect: Rect, id: Id, drawn: bool) -> Response {
    if drawn {
        ui.interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        ui.interact(rect, id, Sense::focusable_noninteractive())
    }
}

/// A heading that is no button. Its words are as far over the covers as those of one that is.
fn plain_heading(ui: &mut Ui, name: &str) {
    let size = vec2(ui.available_width(), HEAD_H - PLAIN_HEAD);
    let (row, words) = ui.allocate_exact_size(size, Sense::hover());
    words.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, name));
    let job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        semibold(t::TYPE_SECTION_SIZE),
        *ON_SURFACE,
    );
    let name = ui.painter().layout_job(job);
    let at = pos2(row.left(), row.bottom() - (HEAD_H + name.size().y) / 2.0);
    ui.painter().galley(at, name, *ON_SURFACE);
}

impl Launcher {
    /// A shelf's heading: its name, how many there are and a quiet chevron, all one button that opens them.
    /// `gap` is the air over it. One that a TV's button hints would cut keeps its place without its words
    /// until the focus comes to it.
    pub(super) fn shelf_heading(&mut self, ui: &mut Ui, heading: Heading<'_>, gap: f32) {
        const COUNT_GAP: f32 = 8.0;
        const CHEVRON: f32 = 18.0;
        const CHEVRON_GAP: f32 = 4.0;
        ui.add_space(gap);
        if heading.plain {
            plain_heading(ui, heading.name);
            return;
        }
        let width = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(width, HEAD_H), Sense::hover());
        let ink = *ON_SURFACE;
        let quiet = *ON_SURFACE_VARIANT;
        let count = ui.painter().layout_no_wrap(
            heading.count.to_string(),
            regular(t::TYPE_SECTION_SIZE),
            quiet,
        );
        let after = COUNT_GAP + count.size().x + CHEVRON_GAP + CHEVRON;
        let tool = if heading.view { HEAD_H } else { 0.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(
            heading.name.to_owned(),
            if crate::theme::plugin::active().is_some() {
                semibold(t::TYPE_SECTION_SIZE)
            } else {
                bold(t::TYPE_SECTION_SIZE)
            },
            ink,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((width - after - tool).max(32.0));
        let name = ui.painter().layout_job(job);
        let words = Rect::from_min_size(row.min, vec2(name.size().x + after, HEAD_H));
        let press = words.expand2(vec2(HEAD_PAD, 0.0));
        let key = format!("heading:{}", heading.key);
        let mid = row.center().y;
        let whole = frame::shows_words(ui.ctx(), mid + t::TYPE_SECTION_LINE / 2.0);
        let drawn = |ui: &Ui, id: Id| whole || ui.memory(|m| m.has_focus(id));
        let id = Id::unique(&key);
        let shown = drawn(ui, id);
        let response = button_place(ui, press, id, shown);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, heading.said.clone())
        });
        let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
        let mut shapes = Vec::new();
        paint_lift(
            &mut shapes,
            ui.ctx(),
            press.shrink2(vec2(0.0, 4.0)),
            crate::theme::plugin_metrics::control(t::RADIUS_CONTROL),
            feel.lift,
        );
        let mut x = words.left();
        let mut line = |galley: std::sync::Arc<egui::Galley>, ink: Color32| {
            let at = pos2(x, mid - galley.size().y / 2.0);
            x += galley.size().x + COUNT_GAP;
            shapes.push(egui::Shape::galley(at, galley, ink));
        };
        line(name, ink);
        line(count, quiet);
        let chevron = Rect::from_min_size(
            pos2(words.right() - CHEVRON, mid - CHEVRON / 2.0 + 0.5),
            Vec2::splat(CHEVRON),
        );
        shapes.extend(icons::shapes(Icon::Right, chevron, quiet));
        if shown {
            ui.painter().extend(shapes);
        }
        let inset = if self.tv {
            glass::focus_reach(ui.ctx()) + RING_AIR
        } else {
            4.0
        };
        focus_ring(
            ui,
            press.shrink2(vec2(0.0, inset)),
            &response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        self.focus_item(&response, &key, false);
        if response.clicked() {
            self.library_filter = heading.filter;
            self.open(Screen::AllGames);
        }
        if heading.view {
            let rect = Rect::from_min_size(
                pos2(row.right() + chrome::ICON_OVERHANG - HEAD_H, row.top()),
                Vec2::splat(HEAD_H),
            );
            let said = tr("View");
            let id = Id::unique("home-view");
            let inset = if self.tv { inset } else { 0.0 };
            let view = if drawn(ui, id) {
                quiet_icon_inset(ui, rect, inset, id, Icon::Sliders, said, true)
            } else {
                let view = button_place(ui, rect, id, false);
                view.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said));
                view
            };
            self.focus_item(&view, "home-view", false);
            if view.clicked() {
                self.open_menu(Dialog::HomeView, Anchor::Below(rect), "home-view".into());
            }
        }
    }

    /// Brings a shelf into view whole, with its heading, when the focus came to something on it. One right `under_stage`
    /// whose art is the ground of the page comes with all of that stage, where both fit.
    pub(super) fn follow_shelf(
        &self,
        ui: &mut Ui,
        before: Option<&str>,
        shelf: Rect,
        under_stage: bool,
    ) {
        if self.focused_key.as_deref() != before {
            let top = ui.min_rect().left_top();
            if under_stage
                && self.stage_is_ground()
                && (self.slims(ui.ctx())
                    || shelf.bottom() - top.y <= frame::page_rect(ui.ctx()).height())
            {
                ui.scroll_to_rect(Rect::from_min_size(top, Vec2::splat(1.0)), Some(Align::TOP));
                return;
            }
            if self.tv {
                centre(ui, shelf);
                return;
            }
            let whole = shelf
                .with_min_y(shelf.top() - self.scroll_inset)
                .with_max_y(shelf.bottom() + frame::focus_foot(ui.ctx()));
            ui.scroll_to_rect(whole, None);
        }
    }

    /// [`Self::follow_shelf`] for a line of a grid or a list on a TV: `ui` holds the line. The first takes the
    /// heading over it along, which starts at `head`.
    pub(in crate::ui) fn centre_line(&self, ui: &Ui, before: Option<&str>, head: Option<f32>) {
        if self.tv && self.focused_key.as_deref() != before {
            let row = ui.min_rect();
            centre(ui, row.with_min_y(head.unwrap_or(row.top())));
        }
    }

    /// [`Self::centre_line`] for the first line of a grid under a row: its heading goes to the top, and the row, which ends at
    /// `over`, just out of sight.
    pub(super) fn lift_line(&self, ui: &Ui, before: Option<&str>, over: f32) {
        if self.tv && self.focused_key.as_deref() != before {
            // As high as the page, so its middle is the page's: egui keeps the page's spacing over what goes to the top.
            let page = Rect::from_min_size(
                pos2(ui.min_rect().left(), over),
                frame::page_rect(ui.ctx()).size(),
            );
            ui.scroll_to_rect(page, Some(Align::Center));
        }
    }

    /// [`Self::centre_line`] for a page of one grid. What stands over its first line (`leads`) can be taller
    /// than the room, so there the page keeps its top, or goes down only until the line shows whole.
    pub(in crate::ui) fn centre_page_line(&self, ui: &Ui, before: Option<&str>, leads: bool) {
        if !leads {
            self.centre_line(ui, before, None);
        } else if self.tv && self.focused_key.as_deref() != before {
            ui.scroll_to_rect(ui.min_rect(), Some(Align::BOTTOM));
        }
    }
}

/// Brings `row` to the middle of the room the page scrolls in. The page's own ends stop it at the first and last row.
fn centre(ui: &Ui, row: Rect) {
    let under = frame::room_top(ui.ctx());
    ui.scroll_to_rect(row.with_min_y(row.top() - under), Some(Align::Center));
}
