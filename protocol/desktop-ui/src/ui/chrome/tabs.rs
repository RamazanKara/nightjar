//! The destinations where the bar has no room for them: across the bottom of a phone, and in iPhone Duo's rail.

use super::*;

impl Launcher {
    /// A phone's destinations across the bottom, down to the window's edge: a home indicator stands on them.
    pub(in crate::ui) fn bottom_bar(
        &mut self,
        page: &Ui,
        blocked: bool,
        commands: &mut Vec<Command>,
    ) {
        const PILL: Vec2 = vec2(58.0, 32.0);
        const ICON: f32 = 23.0;
        const SIDE: f32 = 8.0;
        /// What is left of the other destinations' ink where the page's own has a line and no pill.
        const CALM: f32 = 0.68;
        let ctx = page.ctx();
        let screen = ctx.content_rect();
        let bar = screen.with_min_y(screen.bottom() - frame::foot(ctx));
        let safe = safe_area::safe_area(ctx);
        let places = self.places();
        let place = self.place();
        egui::Area::new(Id::unique("bottom-bar"))
            .accessibility_parent(page.unique_id())
            .order(egui::Order::Middle)
            .fixed_pos(bar.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(bar.size());
                ui.painter().rect_filled(bar, 0.0, frame::canvas(ctx));
                let bare = crate::theme::plugin::art_page();
                if !bare {
                    let line = Stroke::new(1.0, shade::TINT_SEPARATOR.get());
                    ui.painter().hline(bar.x_range(), bar.top() + 0.5, line);
                }
                let row = Rect::from_min_max(
                    pos2(bar.left() + safe.left + SIDE, bar.top()),
                    pos2(
                        bar.right() - safe.right - SIDE,
                        bar.top() + t::SIZE_TAB_BAR_HEIGHT,
                    ),
                );
                let width = row.width() / places.len().max(1) as f32;
                let cell = |n: usize| {
                    Rect::from_min_size(
                        pos2(row.left() + width * n as f32, row.top()),
                        vec2(width, row.height()),
                    )
                };
                let height = PILL.y + 3.0 + t::TYPE_TAB_LINE;
                let pill = |cell: Rect| {
                    let top = cell.center().y - height / 2.0;
                    Rect::from_min_size(pos2(cell.center().x - PILL.x / 2.0, top), PILL)
                };
                if let Some(n) = places.iter().position(|p| Some(*p) == place && !bare) {
                    let key = Id::unique(("bottom-mark", places.len()));
                    paint_mark(
                        ui,
                        key,
                        pill(cell(n)),
                        0.0,
                        crate::theme::plugin_metrics::control(t::RADIUS_CONTROL),
                    );
                }
                for (n, place_here) in places.iter().enumerate() {
                    let on = place == Some(*place_here);
                    let cell = cell(n);
                    let pill = pill(cell);
                    // Without the pill the line under the word marks the page, and the others stand back further.
                    let ink = match on {
                        true => *ON_SURFACE,
                        false if bare => ON_SURFACE_VARIANT.gamma_multiply(CALM),
                        false => *ON_SURFACE_VARIANT,
                    };
                    let word = tab_word(
                        ui,
                        tr(place_here.name()),
                        t::TYPE_TAB_SIZE,
                        width - 4.0,
                        on,
                        ink,
                    );
                    let response =
                        self.destination(ui, *place_here, cell, pill, on, blocked, |ui, _| {
                            let icon = Rect::from_center_size(pill.center(), Vec2::splat(ICON));
                            icons::paint(ui.painter(), place_here.icon(), icon, ink);
                            let at = pos2(
                                cell.center().x - word.size().x / 2.0,
                                pill.bottom() + 3.0 + (t::TYPE_TAB_LINE - word.size().y) / 2.0,
                            );
                            ui.painter().galley(at, word.clone(), ink);
                            if on && bare {
                                underline(ui, at, word.size(), ink);
                            }
                        });
                    // Around what it shows, so the ring stays clear of the window's edge.
                    let shown = Rect::from_center_size(
                        pill.center_top() + vec2(0.0, height / 2.0),
                        vec2(word.size().x.max(PILL.x), height),
                    );
                    focus_ring(
                        ui,
                        shown,
                        &response,
                        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
                    );
                    if self.activate_place(*place_here, &response) {
                        self.go_place(ui, *place_here, commands);
                    }
                }
            });
    }

    /// iPhone Duo's destinations, in a rail at the side (`safe_area::nav_rail_rect`).
    pub(in crate::ui) fn side_rail(
        &mut self,
        page: &Ui,
        duo: safe_area::Duo,
        blocked: bool,
        commands: &mut Vec<Command>,
    ) {
        // The rail keeps its size on the glass, and so does all that is on it.
        let (icon_size, pad) = (duo.fixed(23.0), duo.fixed(4.0));
        let corner = duo.fixed(crate::theme::plugin_metrics::control(t::RADIUS_CONTROL));
        let ctx = page.ctx();
        let places = self.places();
        let place = self.place();
        let screen = ctx.content_rect();
        let rail = safe_area::nav_rail_rect(screen, safe_area::safe_area(ctx), duo, places.len());
        egui::Area::new(Id::unique("duo-side-rail"))
            .accessibility_parent(page.unique_id())
            .order(egui::Order::Middle)
            .fixed_pos(rail.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(rail.size());
                let mut out = Vec::new();
                let round = duo.fixed(crate::theme::plugin_metrics::surface(t::RADIUS_GROUP));
                glass::group(&mut out, ctx, rail, round, group_fill());
                ui.painter().extend(out);
                let inner = rail.shrink(pad);
                let height = inner.height() / places.len().max(1) as f32;
                let tab = |n: usize| {
                    Rect::from_min_size(
                        pos2(inner.left(), inner.top() + height * n as f32),
                        vec2(inner.width(), height),
                    )
                };
                if let Some(n) = places.iter().position(|p| Some(*p) == place) {
                    let key = Id::unique(("rail-mark", places.len()));
                    paint_mark(ui, key, tab(n), 0.0, corner);
                }
                for (n, place_here) in places.iter().enumerate() {
                    let on = place == Some(*place_here);
                    let tab = tab(n);
                    let ink = if on { *ON_SURFACE } else { *ON_SURFACE_VARIANT };
                    let size = duo.fixed(t::TYPE_TAB_SIZE);
                    let word =
                        tab_word(ui, tr(place_here.name()), size, tab.width() - pad, on, ink);
                    let touch = safe_area::rail_touch_rect(screen, rail, tab);
                    let response =
                        self.destination(ui, *place_here, touch, tab, on, blocked, |ui, _| {
                            let icon = Rect::from_center_size(
                                tab.center() - vec2(0.0, duo.fixed(9.0)),
                                Vec2::splat(icon_size),
                            );
                            icons::paint(ui.painter(), place_here.icon(), icon, ink);
                            let at = pos2(
                                tab.center().x - word.size().x / 2.0,
                                tab.bottom() - duo.fixed(14.0) - word.size().y / 2.0,
                            );
                            ui.painter().galley(at, word, ink);
                        });
                    if response.has_focus() {
                        focus_ring_inside(
                            ui.painter(),
                            tab,
                            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
                        );
                    }
                    if self.activate_place(*place_here, &response) {
                        self.go_place(ui, *place_here, commands);
                    }
                }
            });
    }
}

/// A destination's word under its icon, `size` large. A long one in another language gets smaller, not
/// cut.
fn tab_word(
    ui: &Ui,
    word: &str,
    size: f32,
    room: f32,
    on: bool,
    ink: Color32,
) -> std::sync::Arc<egui::Galley> {
    let font = |size: f32| {
        if on && high_contrast() {
            bold(size)
        } else {
            semibold(size)
        }
    };
    let wide = measure(ui, word, font(size));
    let size = if wide > room {
        (size * room / wide).max(size * 2.0 / 3.0)
    } else {
        size
    };
    ui.painter()
        .layout_no_wrap(word.to_owned(), font(size), ink)
}
