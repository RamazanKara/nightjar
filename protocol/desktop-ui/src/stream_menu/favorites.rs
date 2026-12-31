//! Slot editor shared by Settings and Quick. The current slot is replaced in place,
//! or swapped when its new action already occupies another slot.

use super::*;
use nightjar_policy::control_center::favorites::{Favorites, MAX, choices};

/// Use the same names as the stream. Rows that only exist on Android have no desktop picker entry.
pub(super) fn name(id: &str) -> Option<&'static str> {
    Some(match id {
        SCREENSHOT => tr("Screenshot"),
        MUTE_AUDIO => tr("Sound"),
        PICTURE => tr("Picture"),
        "remote_pointer" => tr("Remote as mouse"),
        "privacy_curtain" => tr("Privacy curtain"),
        "monitor_switch" => tr("Switch display"),
        "stream_volume" => tr("Stream volume"),
        "frame_generation" => tr("Frame generation"),
        "night_mode" => tr("Night mode"),
        "color_lut" => tr("3D LUT color calibration"),
        "controller_settings" => tr("Controller settings"),
        "controller_audio" => tr("DualSense USB audio and waveform haptics"),
        "usb_devices" => tr("USB devices"),
        "guests" => tr("Guests"),
        "split_screen" => tr("Split screen"),
        "help" => tr("Help"),
        "home_screen" if cfg!(target_os = "ios") && !crate::config::APP_STORE => tr("Home Screen"),
        "end_host_session" => tr(HostExit::End.label()),
        "rate_change" => return None,
        "record" | "save_clip" | "party_mix" | "reconnect" | "controls_below"
        | "controls_layout" | "flip_screen" | "audio_haptics" => label(id),
        _ if model::tile(id).is_some_and(|t| t.place == model::Place::Grid) => label(id),
        _ => return None,
    })
}

pub fn edit(ui: &mut Ui, saved: &mut String, tv: bool) -> bool {
    let mut row = Favorites::parse(saved);
    let picker = ui.make_persistent_id("favorite-slot");
    let slot = ui
        .data(|d| d.get_temp::<usize>(picker))
        .filter(|n| *n <= row.pins.len() && *n < MAX);
    let mut next = slot;
    let mut changed = false;
    let restore = picker.with("focus");
    let focus = ui.data_mut(|d| d.remove_temp::<usize>(restore));
    let mut index = 0;
    let mut button = |ui: &mut Ui, title: &str, selected: bool| {
        let height = if tv { 72.0 } else { 48.0 };
        let label = RichText::new(title)
            .font(semibold(text::CONTROL))
            .color(cards::inks().0);
        let response = ui.add(
            egui::Button::new(label)
                .wrap()
                .selected(selected)
                .min_size(vec2(ui.available_width(), height)),
        );
        crate::ui::focus_ring(
            ui,
            response.rect,
            &response,
            crate::theme::plugin_metrics::control_u8(crate::theme::radius::CONTROL),
        );
        if focus == Some(index) {
            response.request_focus();
            response.scroll_to_me(None);
        }
        index += 1;
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        response.clicked()
    };
    if let Some(at) = slot {
        if button(ui, tr("Cancel"), false) {
            next = None;
        }
        if at < row.pins.len() && button(ui, tr("Remove"), false) {
            row.set(at, "");
            changed = true;
        }
        for id in choices() {
            let Some(title) = name(id) else { continue };
            let current = row.pins.iter().position(|pin| *pin == id);
            if current.is_some() && at == row.pins.len() {
                continue;
            }
            let title = current.map_or_else(|| title.to_owned(), |n| format!("{}. {title}", n + 1));
            if button(ui, &title, current == Some(at)) {
                row.set(at, id);
                changed = true;
            }
        }
        if changed {
            next = None;
        }
    } else {
        let state = if row.compact { tr("On") } else { tr("Off") };
        if button(ui, &format!("{} · {state}", tr("Compact")), row.compact) {
            row.compact = !row.compact;
            changed = true;
        }
        for (i, id) in row.pins.iter().enumerate() {
            let title = name(id).unwrap_or_else(|| tr("Unavailable"));
            if button(ui, &format!("{}. {title}", i + 1), false) {
                next = Some(i);
            }
        }
        if row.pins.len() < MAX && button(ui, tr("Add"), false) {
            next = Some(row.pins.len());
        }
        if button(ui, tr("Reset"), false) {
            row = Favorites::parse("");
            changed = true;
        }
    }
    if slot != next {
        ui.data_mut(|d| {
            d.insert_temp(restore, slot.map_or(0, |at| at + 1));
            d.remove::<usize>(picker);
            if let Some(at) = next {
                d.insert_temp(picker, at);
            }
        });
    }
    if changed {
        *saved = row.encode();
    }
    changed
}

/// Inline so the existing page owns focus, scrolling and the only glass surface.
pub fn quick_editor(ui: &mut Ui, saved: &mut String) -> bool {
    let tv = crate::ui::control_center::tv(ui.ctx());
    menu_style::fold(ui, "edit-control-center", tr("Edit Control Center"), |ui| {
        edit(ui, saved, tv)
    })
    .unwrap_or(false)
}
