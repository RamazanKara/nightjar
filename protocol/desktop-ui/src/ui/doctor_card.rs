//! The Stream Doctor card in the Control Center (Stream Doctor 2.0, item 11): the stage that cost
//! the stream its smoothness as a title, the number behind it in one line, two plain sentences,
//! one button per remedy for this stream with Undo while one is in force, advice, one line of
//! upscaler guidance, and the technical measurements in a drawer that starts closed, with Copy
//! report under it. It draws what `nightjar_policy::doctor_v2::diagnose` decided and what the
//! stream can undo; it decides nothing and asks the PC for nothing (the app runs the
//! [`Action`] it answers). Drawn only inside the open doctor fold, on the dock's own surface:
//! no blur, and every button takes the keyboard and controller focus like the rest of the dock.

pub mod copy;

use egui::{Color32, Id, Response, RichText, Sense, Ui, WidgetInfo, vec2};
use nightjar_policy::doctor_v2::{ActiveUpscaler, Diagnosis, Remedy, RootCause};
use nightjar_policy::stream_problems::{Colour, Press};
use rubylight_native_api::doctor::DoctorSnapshot;

use super::control_center_cards as cards;
use crate::menu_style;
use crate::strings::tr;
use crate::theme::{CONTROL_HEIGHT, OUTLINE, radius, regular, semibold, space, text};

/// What the card shows.
pub struct View<'a> {
    pub diagnosis: &'a Diagnosis,
    /// The host's snapshot while it offers the doctor: its numbers go in the drawer.
    pub host: Option<&'a DoctorSnapshot>,
    /// This device owns the stream; always so without the host's doctor. A guest's card hides
    /// the remedies, which change the PC.
    pub owner: bool,
    /// The upscaler the settings run, named by the guidance line.
    pub upscaler: ActiveUpscaler,
    /// A remedy or its undo is on its way: the buttons wait for it.
    pub busy: bool,
    /// A bitrate step-down of the doctor's is in force and may be undone.
    pub undo_bitrate: bool,
    /// A Wi-Fi keep-awake trial of the doctor's is in force and may be undone.
    pub undo_wifi_keepawake: bool,
    /// A resolution step-down of the doctor's is in force and may be undone.
    pub undo_resolution: bool,
    /// The bitrate step-down can no longer be undone: something else changed the bitrate since.
    pub replaced: bool,
    /// This device's own report (`stream::doctor::report_text`), for the drawer.
    pub technical: &'a str,
    /// Platform-specific non-blocking advice bullets (e.g. SteamOS Gamescope VRR overlay hint).
    pub extra_advice: &'a [String],
    /// What the PC says about the picture's colours.
    pub colour: &'a [Colour],
}

/// What the player asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Apply(Remedy),
    ChangePackets,
    UndoBitrate,
    UndoWifiKeepAwake,
    UndoResolution,
    /// The button at a line about the picture's colours.
    Colour(Press),
    /// Copy [`report`] to the clipboard.
    Copy,
}

/// Where egui keeps whether the technical drawer is open: closed at first, as the player left it
/// after that.
pub fn technical_id() -> Id {
    Id::unique("stream-doctor-technical")
}

/// The remedies the card offers: none while it gathers, none to a guest.
pub fn offered<'a>(view: &View<'a>) -> &'a [Remedy] {
    if view.owner && view.diagnosis.cause != RootCause::Gathering {
        &view.diagnosis.remedies
    } else {
        &[]
    }
}

/// The quiet lines under the buttons: why they wait or are hidden.
fn notes(view: &View<'_>) -> Vec<&'static str> {
    let mut notes = Vec::new();
    if view.busy {
        notes.push(tr("Waiting for the PC…"));
    }
    if !view.owner
        && view.diagnosis.cause != RootCause::Gathering
        && !view.diagnosis.remedies.is_empty()
    {
        notes.push(tr("Host device only"));
    }
    if view.replaced {
        notes.push(tr(
            "The PC’s bitrate has changed since the trial. Undo was cancelled to preserve that change.",
        ));
    }
    notes
}

/// The advice, platform hints and, last, the upscaler guidance.
fn advice_lines(view: &View<'_>) -> Vec<String> {
    let d = view.diagnosis;
    let mut lines: Vec<String> = d.advice.iter().map(copy::advice).collect();
    lines.extend(view.extra_advice.iter().cloned());
    lines.extend(copy::upscaler(&d.upscaler, view.upscaler));
    lines
}

/// The card as plain text, for Copy report: its words, then the measurements.
pub fn report(view: &View<'_>) -> String {
    let d = view.diagnosis;
    let mut text = copy::title(d).to_owned();
    if let Some(key) = copy::key_line(&d.key) {
        text.push('\n');
        text.push_str(&key);
    }
    text.push('\n');
    text.push_str(copy::explanation(d));
    for line in view.colour {
        text.push('\n');
        text.push_str(&copy::colour(line));
    }
    for line in advice_lines(view) {
        text.push_str("\n• ");
        text.push_str(&line);
    }
    text.push_str("\n\n");
    text.push_str(view.technical);
    if let Some(host) = view.host.and_then(copy::host_lines) {
        text.push_str("\n\n");
        text.push_str(&host);
    }
    text
}

/// A button like `menu_style::button` whose label wraps instead of ending in an ellipsis: a remedy
/// names its target, and the panel is narrow.
fn button(ui: &mut Ui, label: &str) -> Response {
    const SIDE: f32 = 14.0;
    let enabled = ui.is_enabled();
    let tone = super::Tone::Quiet;
    let ink = if enabled { tone.ink(false) } else { *OUTLINE };
    let width = ui.available_width();
    let galley = ui.painter().layout(
        label.to_owned(),
        semibold(text::LABEL),
        ink,
        (width - 2.0 * SIDE).max(crate::theme::plugin_metrics::gap(space::L)),
    );
    let size = vec2(
        (galley.size().x + 2.0 * SIDE).min(width),
        (galley.size().y + 2.0 * crate::theme::plugin_metrics::gap(space::M)).max(CONTROL_HEIGHT),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let mut shapes = Vec::new();
    tone.paint(&mut shapes, ui.ctx(), rect, r);
    super::lift_shapes(
        &mut shapes,
        ui.ctx(),
        rect,
        r,
        enabled && response.hovered(),
        enabled && response.is_pointer_button_down_on(),
    );
    ui.painter().extend(shapes);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, ink);
    menu_style::ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}

/// The button of a line about the picture's colours, right under its text; what it does when
/// pressed. One press runs at a time, so it stays usable, and with it the focus.
pub fn colour_line(ui: &mut Ui, line: &Colour) -> Option<Press> {
    let press = line.press()?;
    let label = copy::colour_button(line)?;
    button(ui, &label).clicked().then_some(press)
}

/// Wrapped words of the card.
fn words(ui: &mut Ui, words: &str, font: egui::FontId, color: Color32) {
    ui.add(egui::Label::new(RichText::new(words).font(font).color(color)).wrap());
}

/// One frame of the card; answers what the player asked for.
pub fn show(ui: &mut Ui, view: &View<'_>) -> Option<Action> {
    let d = view.diagnosis;
    let (ink, quiet) = cards::inks();
    let mut action = None;
    ui.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::XS);
    words(ui, copy::title(d), semibold(text::BODY), ink);
    if let Some(key) = copy::key_line(&d.key) {
        words(ui, &key, semibold(text::LABEL), ink);
    }
    words(ui, copy::explanation(d), regular(text::LABEL), quiet);
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    let mut wanted: Vec<(String, Action)> = offered(view)
        .iter()
        .map(|remedy| (copy::remedy(remedy), Action::Apply(*remedy)))
        .collect();
    use nightjar_policy::doctor_v2::packets::Status;
    if let Some(status) = d.packets {
        let line = match status {
            Status::Offer => {
                wanted.push((
                    tr("Try smaller packets and reconnect").into(),
                    Action::ChangePackets,
                ));
                None
            }
            Status::Watching => Some(tr("Comparing network drops. Keep playing.")),
            Status::Helped | Status::Saved => {
                wanted.push((
                    tr("Restore Auto and reconnect").into(),
                    Action::ChangePackets,
                ));
                Some(tr(
                    "Smaller packets helped. Saved for this PC on this network.",
                ))
            }
            Status::NoBetter => Some(tr("Smaller packets did not help. Auto restored.")),
            Status::Inconclusive => Some(tr("Too little data to compare. Auto restored.")),
        };
        if let Some(line) = line {
            words(ui, line, regular(text::LABEL), quiet);
        }
    }
    for (shown, label, undo) in [
        (
            view.undo_wifi_keepawake,
            tr("Undo keep Wi-Fi awake"),
            Action::UndoWifiKeepAwake,
        ),
        (
            view.undo_bitrate,
            tr("Undo bitrate trial"),
            Action::UndoBitrate,
        ),
        (
            view.undo_resolution,
            tr("Undo resolution change"),
            Action::UndoResolution,
        ),
    ] {
        if shown {
            wanted.push((label.to_owned(), undo));
        }
    }
    ui.add_enabled_ui(!view.busy, |ui| {
        ui.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::S);
        for (label, asked) in wanted {
            if button(ui, &label).clicked() {
                action = Some(asked);
            }
        }
    });
    for note in notes(view) {
        words(ui, note, regular(text::LABEL), quiet);
    }
    for line in view.colour {
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        words(ui, &copy::colour(line), regular(text::LABEL), ink);
        if let Some(press) = colour_line(ui, line) {
            action = Some(Action::Colour(press));
        }
    }
    for line in advice_lines(view) {
        words(ui, &format!("• {line}"), regular(text::LABEL), quiet);
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    let mut drawer = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        technical_id(),
        false,
    );
    let label = if drawer.is_open() {
        tr("Hide technical measurements")
    } else {
        tr("Show technical measurements")
    };
    if button(ui, label).clicked() {
        drawer.toggle(ui);
    }
    drawer.show_body_unindented(ui, |ui| {
        words(ui, view.technical, regular(text::CAPTION), quiet);
        if let Some(host) = view.host.and_then(copy::host_lines) {
            words(ui, &host, regular(text::CAPTION), quiet);
        }
    });
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    if button(ui, tr("Copy report")).clicked() {
        action = Some(Action::Copy);
    }
    action
}

#[cfg(test)]
mod tests;
