//! Mobile settings pages use the same groups, switches and navigation on either form factor.
use super::*;
use crate::ui::popover::{self, PopoverItem, PopoverLeading};

/// Present a whole settings page, retaining the underlying section's scroll and layer.
pub(in crate::ui) fn show(
    ctx: &egui::Context,
    id: Id,
    title: &str,
    done: bool,
    content: impl FnOnce(&mut Ui),
) -> bool {
    let mut back = false;
    let screen = ctx.content_rect();
    let mut safe = super::super::safe_area::safe_area(ctx).inset_rect(screen);
    safe.max.y = safe
        .bottom()
        .min(screen.bottom() - super::super::safe_area::keyboard_inset_bottom(ctx));
    let width = (safe.width() - 32.).clamp(1., 600.);
    safe.min.x = safe.center().x - width / 2.;
    safe.max.x = safe.min.x + width;
    safe.min.y += 4.;
    egui::Modal::new(id.with("page"))
        .frame(Frame::new().fill(*NIGHT))
        .backdrop_color(*NIGHT)
        .show(ctx, |outer| {
            outer.set_min_size(screen.size());
            let mut ui = outer.new_child(
                UiBuilder::new()
                    .max_rect(safe)
                    .layout(Layout::top_down(Align::Min)),
            );
            ui.set_clip_rect(safe);
            let name = tr(title);
            let action = if done {
                Size::CONTROL.width(&ui, false, tr("Done")) + 8.
            } else {
                0.
            };
            let text = ui.painter().layout(
                name.to_owned(),
                semibold(text::TITLE),
                *ON_SURFACE,
                (width - 56. - action).max(1.),
            );
            let (r, _) =
                ui.allocate_exact_size(vec2(width, text.size().y.max(48.)), Sense::hover());
            let mut header = ui.new_child(
                UiBuilder::new()
                    .max_rect(r)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let arrow = button_with(
                &mut header,
                Some(id.with("back")),
                Some(Icon::Back),
                "",
                None,
                Tone::Quiet,
                Size::CONTROL,
            );
            name_for_readers(&header, &arrow, "Back", "");
            back = arrow.clicked();
            ui.painter().galley(
                pos2(r.left() + 56., r.center().y - text.size().y / 2.),
                text,
                *ON_SURFACE,
            );
            if done {
                let mut end = ui.new_child(
                    UiBuilder::new()
                        .max_rect(r)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                back |= primary_button(&mut end, "Done").clicked();
            }
            ui.add_space(7.);
            let height = ui.available_height().max(1.);
            egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false])
                .max_height(height)
                .show(&mut ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.;
                    content(ui);
                    flush_group_run(ui.ctx());
                    ui.add_space(16.);
                });
        });
    back || ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
}

#[derive(Clone, Copy)]
pub(in crate::ui) enum End {
    Value,
    Arrow,
    Switch(bool),
    Menu(bool),
}

/// Labels supplied by the caller include player-entered layout names. Translate only literals.
pub(in crate::ui) fn line(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    icon: Option<Icon>,
    end: End,
) -> (Response, Option<Response>) {
    let left = if icon.is_some() { 62. } else { 16. };
    let right = match end {
        End::Value | End::Arrow => 36.,
        End::Switch(_) => 72.,
        End::Menu(_) => 84.,
    };
    let available = (ui.available_width() - left - right).max(1.);
    let p = ui.painter().clone();
    let title_g = p.layout(
        title.to_owned(),
        semibold(text::BODY),
        *ON_SURFACE,
        available,
    );
    let muted = if matches!(end, End::Value) {
        text::BODY
    } else {
        text::LABEL
    };
    let detail_g = p.layout(
        detail.to_owned(),
        regular(muted),
        *ON_SURFACE_VARIANT,
        available,
    );
    let stacked = !detail.is_empty()
        && (!matches!(end, End::Value) || title_g.size().x + detail_g.size().x + 10. > available);
    let height = if stacked {
        title_g.size().y + 2. + detail_g.size().y
    } else {
        title_g.size().y
    };
    let r = surface_row(ui, (height + 14.).max(56.), left);
    let mut hit = r;
    if matches!(end, End::Menu(_)) {
        hit.max.x -= 56.;
    }
    let id = ui.next_auto_id().with("setting row");
    let response = ui.interact(hit, id, Sense::click());
    // Titles and details can be player-entered names: never pass them through tr() again.
    let set_reader_text = |ui: &Ui, id: Id| {
        ui.ctx().accesskit_node_builder(id, |node| {
            if node.role() != egui::Role::Label
                && node.label().is_none_or(|l| l.trim().is_empty())
                && node.labelled_by().is_empty()
            {
                node.set_label(title);
            }
            if !detail.is_empty() && node.description().is_none() {
                node.set_description(detail);
            }
        });
    };
    focused_surface_row(ui, &response);
    let y = r.center().y - height / 2.;
    p.galley(pos2(r.left() + left, y), title_g, *ON_SURFACE);
    if !detail.is_empty() {
        let at = if stacked {
            pos2(r.left() + left, y + height - detail_g.size().y)
        } else {
            pos2(
                r.right() - right - detail_g.size().x,
                r.center().y - detail_g.size().y / 2.,
            )
        };
        p.galley(at, detail_g, *ON_SURFACE_VARIANT);
    }
    let glyph = |symbol, x, size, ink| {
        icons::paint(
            &p,
            symbol,
            Rect::from_center_size(pos2(x, r.center().y), Vec2::splat(size)),
            ink,
        )
    };
    if let Some(icon) = icon {
        let at = pos2(r.left() + 32., r.center().y);
        p.rect_filled(
            Rect::from_center_size(at, Vec2::splat(32.)),
            12.,
            *SURFACE_HIGH,
        );
        glyph(icon, at.x, 18., *ON_SURFACE);
    }
    let mut more = None;
    match end {
        End::Arrow | End::Value => {
            glyph(Icon::Right, r.right() - 22., 16., *ON_SURFACE_VARIANT);
            set_reader_text(ui, response.id);
        }
        End::Menu(on) => {
            if on {
                glyph(Icon::Check, r.right() - 66., 22., *ACCENT_TEXT);
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, title)
            });
            set_reader_text(ui, response.id);
            let button =
                Rect::from_center_size(pos2(r.right() - 28., r.center().y), Vec2::splat(48.));
            let more_label = tr("More");
            let more_button = quiet_icon(
                ui,
                button,
                id.with("more"),
                Icon::Dots,
                more_label,
                true,
            );
            ui.ctx().accesskit_node_builder(more_button.id, |node| {
                node.set_label(more_label);
                node.set_description(title);
            });
            more = Some(more_button);
        }
        End::Switch(on) => {
            let rect = Rect::from_center_size(
                pos2(r.right() - 42., r.center().y),
                vec2(design_tokens::SIZE_SWITCH_W, design_tokens::SIZE_SWITCH_H),
            );
            let mut shapes = Vec::new();
            switch_shapes(
                &mut shapes,
                ui.ctx(),
                rect,
                switch_along(ui.ctx(), response.id, on),
            );
            p.extend(shapes);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), on, title)
            });
            set_reader_text(ui, response.id);
        }
    }
    (response, more)
}

pub(in crate::ui) fn switch(ui: &mut Ui, title: &str, on: &mut bool) {
    if line(ui, tr(title), "", None, End::Switch(*on)).0.clicked() {
        *on = !*on;
        super::super::feedback_hook::report(
            ui.ctx(),
            nightjar_policy::ui_feedback_contract::Event::Toggle,
        );
    }
}

pub(in crate::ui) fn menu(
    ui: &Ui,
    response: &Response,
    names: &[String],
    selected: Option<usize>,
    danger: Option<usize>,
) -> Option<usize> {
    let id = response.id.with("choices");
    let ctx = ui.ctx();
    if response.clicked() {
        ctx.data_mut(|d| d.insert_temp(id, true));
        popover::reset_focus_state(ctx, id);
        ctx.request_repaint();
        return None;
    }
    let mut open = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or_default();
    if !open {
        return None;
    }
    let items = names
        .iter()
        .enumerate()
        .map(|(i, name)| PopoverItem {
            id: i.to_string(),
            label: name.clone(),
            selected: selected == Some(i),
            leading: PopoverLeading::None,
            count: None,
        })
        .collect::<Vec<_>>();
    let mut anchor = response.rect;
    if anchor.width() < 264. {
        anchor.min.x = anchor.max.x - 264.;
    }
    let answer = popover::menu_with_danger(ctx, id, anchor, &items, danger, &mut open);
    if !open || answer.is_some() {
        ctx.data_mut(|d| d.remove::<bool>(id));
    }
    answer
}

pub(in crate::ui) fn choice<T: PartialEq>(
    ui: &mut Ui,
    title: &str,
    value: &mut T,
    mut items: Vec<(T, String)>,
) {
    let selected = items.iter().position(|(v, _)| v == value);
    let names = items.iter().map(|(_, n)| n.clone()).collect::<Vec<_>>();
    let name = selected.map_or_else(|| tr("None"), |i| names[i].as_str());
    let r = line(ui, tr(title), name, None, End::Value).0;
    if let Some(i) = menu(ui, &r, &names, selected, None) {
        *value = items.swap_remove(i).0;
    }
}

pub(in crate::ui) fn percent(ui: &mut Ui, title: &str, value: &mut u8) {
    let r = surface_row(ui, 108., 16.);
    let inner = r.shrink2(vec2(16., 4.));
    let p = ui.painter();
    p.text(
        inner.left_top() + vec2(0., 18.),
        Align2::LEFT_CENTER,
        tr(title),
        semibold(text::BODY),
        *ON_SURFACE,
    );
    p.text(
        inner.right_top() + vec2(0., 18.),
        Align2::RIGHT_CENTER,
        format!("{value}%"),
        regular(text::BODY),
        *ON_SURFACE_VARIANT,
    );
    let mut ui = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(inner.min + vec2(0., 38.), inner.max))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let id = ui.scope_id().with(title);
    let response = bare_slider(&mut ui, id, value, 10..=100, 1., inner.width(), true);
    name_for_readers(&ui, &response, title, "");
}
