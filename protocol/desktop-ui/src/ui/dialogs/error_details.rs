//! A failure says what happened and what to do. Ports, codes and reports stay available on request.

use super::*;

pub(in crate::ui) use nightjar_policy::connect_text::split_failure as split;

/// A separate, stable focus target. A new failure, even a repeat for the same PC, starts closed.
pub(in crate::ui) fn expanded(ui: &mut Ui, id: Id, first: bool) -> bool {
    let key = id.with("expanded");
    let mut open = !first && ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let label = if open {
        tr("Hide details")
    } else {
        tr("Details")
    };
    let response = button_with(ui, Some(id), None, label, None, Tone::Quiet, Size::CONTROL);
    if response.clicked() {
        open = !open;
        ui.ctx().request_repaint();
    }
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_expanded(open));
    ui.data_mut(|d| d.insert_temp(key, open));
    open
}

/// Keep a touch dismissal available without adding a second answer beside the main action.
fn title(ui: &mut Ui, label: &str, can_retry: bool) -> bool {
    if !can_retry {
        dialog_title(ui, label);
        return false;
    }
    let size = Size::CONTROL;
    let top = ui.available_rect_before_wrap().right_top();
    let rect = Rect::from_min_size(top - vec2(size.height, 0.0), Vec2::splat(size.height));
    let close = Face::new(Some(Icon::Close), "", Tone::Quiet, size).said(tr("Close"));
    let response = button_in(ui, rect, Id::unique("error-close"), close, true);
    let width = (ui.available_width() - size.height - space::S).max(0.0);
    ui.allocate_ui(vec2(width, size.height), |ui| {
        ui.set_max_width(width);
        dialog_title(ui, label);
    });
    response.on_hover_text(tr("Close")).clicked()
}

/// Keep Details directly above the main action so Up and Down work on a D-pad.
fn action_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), Size::CONTROL.height),
        Layout::right_to_left(Align::Center),
        add,
    )
    .inner
}

/// Reports can be several screens long. Keep the primary action outside their scroll area.
pub(super) fn dialog(
    ui: &mut Ui,
    heading: &str,
    (lead, detail): (&str, &str),
    action: Option<&str>,
    first: bool,
    ink: Color32,
) -> (Response, bool) {
    fit_width(ui, 440.0);
    let mut dismiss = false;
    pairing_panel::body(ui, 1, first, |ui| {
        dismiss = title(ui, heading, action.is_some());
        ui.add(egui::Label::new(RichText::new(lead).color(ink)).wrap());
        if !detail.is_empty()
            && action_row(ui, |ui| expanded(ui, Id::unique("error-details"), first))
        {
            ui.add(egui::Label::new(RichText::new(detail).color(ON_SURFACE_VARIANT)).wrap());
        }
    });
    let response = action_row(ui, |ui| {
        button_with(
            ui,
            Some(Id::unique("error-action")),
            None,
            action.unwrap_or(tr("OK")),
            None,
            Tone::Primary,
            Size::CONTROL,
        )
    });
    if first {
        response.request_focus();
    }
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(lead));
    (response, dismiss)
}
