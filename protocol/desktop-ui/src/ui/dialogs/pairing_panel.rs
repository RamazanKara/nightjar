//! The PC selected for pairing, where to enter its PIN, and recovery after a failed attempt.
//! Keep the actions within reach even if a translation or PC name needs another line.

use super::*;

/// The panel's column.
const WIDTH: f32 = 392.0;
/// A PIN's digit, what a short window makes of it, and the line it stands in.
const DIGIT: f32 = 72.0;
const DIGIT_SHORT: f32 = 48.0;
const DIGIT_LINE: f32 = 1.1;
/// Between the panel's two buttons: room for the focus ring of the one beside the other.
const BUTTON_GAP: f32 = space::L;
const BUTTON: Size = Size::CONTROL;

pub(in crate::ui) fn form_button(ui: &mut Ui, words: &str, tone: Tone, enabled: bool) -> Response {
    ui.add_enabled(enabled, |ui: &mut Ui| button(ui, None, words, tone, BUTTON))
}

/// The most rows [`dialog_buttons`] needs for these buttons: one, or one each when they don't fit.
pub(in crate::ui) fn form_rows<'a>(ui: &Ui, words: impl Iterator<Item = &'a str>) -> usize {
    let widths: Vec<f32> = words
        .map(|label| chrome::measure(ui, label, semibold(BUTTON.font)) + 2.0 * BUTTON.pad)
        .collect();
    let gaps = widths.len().saturating_sub(1) as f32 * space::S;
    if widths.iter().sum::<f32>() + gaps > ui.available_width() {
        widths.len()
    } else {
        1
    }
}

/// Keep Add and Cancel together. On a narrow window the clipboard shortcut
/// takes its own row, next to the address it fills.
pub(super) fn separate_paste(ui: &Ui) -> bool {
    let buttons: f32 = [tr("Add"), tr("Paste link"), tr("Cancel")]
        .into_iter()
        .map(|label| chrome::measure(ui, label, semibold(BUTTON.font)) + 2.0 * BUTTON.pad)
        .sum();
    buttons + 2.0 * space::M > ui.available_width()
}

pub(super) fn paste_row(ui: &mut Ui) -> Response {
    wide_row(ui, tr("Paste link"))
}

/// A quiet button as wide as the dialog, on a row of its own.
pub(super) fn wide_row(ui: &mut Ui, words: &str) -> Response {
    ui.add_space(space::S);
    button_at_least(
        ui,
        None,
        None,
        words,
        None,
        Tone::Quiet,
        BUTTON,
        ui.available_width(),
    )
}

/// Keep the controller keyboard's key sizes and let focus reveal the next
/// column or row in a small window. The address and actions remain visible.
pub(super) fn form_pad(
    ui: &mut Ui,
    words: &mut String,
    limit: Option<usize>,
    rows: usize,
    first: bool,
) -> Response {
    let width = ui.available_width();
    let footer = rows as f32 * (BUTTON.height + BUTTON_GAP);
    let room = ui.ctx().content_rect().height()
        - 2.0 * (DIALOG_MARGIN + space::M)
        - footer
        - ui.min_rect().height();
    let pad = Id::unique("pairing-form-pad");
    let mut keys = egui::ScrollArea::both();
    if first {
        keys = keys.scroll_offset(Vec2::ZERO);
    }
    keys.id_salt(pad)
        .auto_shrink([false, true])
        .max_height(room.max(48.0))
        .show(ui, |ui| {
            // text_pad has ten 36-point keys per row with four-point gaps.
            // The focus follower needs the full content bounds before layout.
            const RING: i8 = 7;
            ui.set_width(width.max(396.0 + 2.0 * f32::from(RING)));
            crate::gui::follow_focus_under(ui, pad, 0.0);
            egui::Frame::new()
                .inner_margin(Margin::same(RING))
                .show(ui, |ui| text_pad(ui, words, limit))
                .inner
        })
        .inner
}

/// The instructions can scroll in landscape. The actions stay on screen.
pub(in crate::ui) fn body(ui: &mut Ui, rows: usize, first: bool, add: impl FnOnce(&mut Ui)) {
    let (large, _) = gaps(ui);
    let footer = rows as f32 * (BUTTON.height + BUTTON_GAP);
    let room = ui.ctx().content_rect().height() - 2.0 * (DIALOG_MARGIN + space::M) - footer - large;
    let height = room.max(72.0);
    ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
    let mut steps = egui::ScrollArea::vertical();
    if first {
        steps = steps.vertical_scroll_offset(0.0);
    }
    steps
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            add(ui);
            // The D-pad must be able to read the rest even with focus on the last action.
            if ui.min_rect().height() > height {
                let direction = ui.input(|i| {
                    if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::PageDown) {
                        -1.0
                    } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::PageUp) {
                        1.0
                    } else {
                        0.0
                    }
                });
                if direction != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, direction * height * 0.7));
                }
            }
        });
    ui.add_space(large);
}

/// The larger and the smaller gap between the panel's parts: closer in a short window.
fn gaps(ui: &Ui) -> (f32, f32) {
    if short_window(ui.ctx()) {
        (space::M, space::S)
    } else {
        (space::L, space::M)
    }
}

/// One step of Help.
fn step(ui: &mut Ui, icon: Icon, title: &str, words: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        let (mark, _) = ui.allocate_exact_size(Vec2::splat(text::TITLE), Sense::hover());
        icons::paint(ui.painter(), icon, mark, *ON_SURFACE_VARIANT);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            ui.label(
                RichText::new(title)
                    .font(semibold(text::BODY))
                    .color(ON_SURFACE),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(words)
                        .font(regular(text::BODY))
                        .color(ON_SURFACE_VARIANT),
                )
                .wrap(),
            );
        });
    });
}

/// The PIN across the panel, each digit in the middle of its share: it reads in tabular figures. A
/// screen reader hears it as one.
fn digits(ui: &mut Ui, pin: &str) {
    let room = ui.available_width();
    let share = room / pin.chars().count().max(1) as f32;
    // A short window and a long PIN get smaller digits before they touch.
    let most = if short_window(ui.ctx()) {
        DIGIT_SHORT
    } else {
        DIGIT
    };
    let size = most.min(share * 0.9);
    let (row, response) = ui.allocate_exact_size(vec2(room, size * DIGIT_LINE), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, pin));
    for (n, digit) in pin.chars().enumerate() {
        ui.painter().text(
            pos2(row.left() + (n as f32 + 0.5) * share, row.center().y),
            egui::Align2::CENTER_CENTER,
            digit,
            bold(size),
            *ON_SURFACE,
        );
    }
}

/// Where the PIN goes: the message every PC app puts up for a new device, then, quieter, the page
/// behind it for whoever missed the message.
fn where_to_enter(ui: &mut Ui, guide: bool) {
    let page = if guide {
        tr("No message? Open the streaming app there and select Devices.")
    } else {
        tr("No message? Open the streaming app’s web page there and select PIN.")
    };
    for (line, ink) in [
        (
            tr(
                "On the PC, a message about this device has appeared. Click it and enter the PIN above.",
            ),
            ON_SURFACE,
        ),
        (page, ON_SURFACE_VARIANT),
    ] {
        let words = RichText::new(line).font(regular(text::BODY)).color(ink);
        ui.add(egui::Label::new(words).wrap());
    }
}

/// The panel while the PC is waited for: its PIN, where to type it, and Cancel, which it returns.
/// A pairing with no PIN to show (a one-time PIN was typed here) waits with its name alone.
pub(super) fn waiting(ui: &mut Ui, name: &str, pin: &str, guide: bool, first: bool) -> Response {
    fit_width(ui, WIDTH);
    let (_, small) = gaps(ui);
    let waits = tr("Waiting for the PC…");
    let cancel = tr("Cancel");
    // Beside Cancel where both fit, else the last line over it.
    let beside = waiting_width(ui, waits) + BUTTON_GAP + BUTTON.width(ui, false, cancel)
        <= ui.available_width();
    body(ui, 1, first, |ui| {
        dialog_title(ui, trf("Pair with {}", &[&name]));
        if !pin.is_empty() {
            ui.add_space(small);
            digits(ui, pin);
            ui.add_space(small);
            where_to_enter(ui, guide);
        }
        if !beside {
            ui.add_space(small);
            waiting_row(ui, waits);
        }
    });
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), BUTTON.height),
        Layout::right_to_left(Align::Center),
        |ui| {
            let id = Some(Id::unique("pairing-cancel"));
            let cancel = button_with(ui, id, None, cancel, None, Tone::Quiet, BUTTON);
            if beside {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    waiting_line(ui, waits)
                });
            }
            cancel
        },
    )
    .inner
}

/// Allow two translated button labels to share a row only when both fit.
fn stacked(ui: &Ui, primary: &str, secondary: &str) -> bool {
    let wide = [primary, secondary].map(|words| BUTTON.width(ui, false, words));
    wide[0] + space::S + wide[1] > ui.available_width()
}

/// The panel's two buttons: at its end as in every dialog, or one over the other across it.
fn buttons(
    ui: &mut Ui,
    primary: &str,
    secondary: &str,
    stack: bool,
    enabled: bool,
) -> (Response, Response) {
    let (wide, layout) = if stack {
        let across = Layout::top_down(Align::Center);
        (ui.available_width(), across)
    } else {
        (0.0, Layout::right_to_left(Align::Center))
    };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), BUTTON.height), layout, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(if stack { BUTTON_GAP } else { space::S });
        let main = ui.add_enabled(enabled, |ui: &mut Ui| {
            button_at_least(ui, None, None, primary, None, Tone::Primary, BUTTON, wide)
        });
        let other = button_at_least(ui, None, None, secondary, None, Tone::Quiet, BUTTON, wide);
        (main, other)
    })
    .inner
}

pub(super) fn help(ui: &mut Ui, first: bool) -> (Response, Option<Response>) {
    fit_width(ui, WIDTH);
    let (done, guide) = (tr("Got it"), tr("Pairing guide"));
    let stack = crate::device::HAS_BROWSER && stacked(ui, done, guide);
    body(ui, if stack { 2 } else { 1 }, first, |ui| {
        dialog_title(ui, tr("Connect to your PC"));
        let [app, pair, _] = PAIRING_STEPS;
        for ((title, words), icon) in
            [app, pair, PC_MISSING]
                .into_iter()
                .zip([Icon::Monitor, Icon::Key, Icon::Network])
        {
            ui.add_space(gaps(ui).0);
            step(ui, icon, tr(title), tr(words));
        }
    });
    if crate::device::HAS_BROWSER {
        let (done, guide) = buttons(ui, done, guide, stack, true);
        (done, Some(guide))
    } else {
        let end = Layout::right_to_left(Align::Center);
        let row = vec2(ui.available_width(), BUTTON.height);
        let done = ui
            .allocate_ui_with_layout(row, end, |ui| button(ui, None, done, Tone::Primary, BUTTON))
            .inner;
        (done, None)
    }
}
