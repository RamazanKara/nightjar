//! Work's Devices: this device's peripherals in the workstation, class by class behind the PC's
//! grants, and what of the clipboard and the notifications passes between the two.

use egui::{Id, Ui};

use crate::strings::tr;
use crate::theme::{ERROR, OK, OUTLINE, space};
use crate::ui::Icon;
use crate::ui::widgets::flush_group_run;

use super::model::{PeripheralClass, WorkHostState, WorkIntent, WorkPeripheralDevice};
use super::rows::{self, Act, Item, Line};

pub const CLIPBOARD_READ_ID: &str = "work-device-clipboard-read";
pub const CLIPBOARD_WRITE_ID: &str = "work-device-clipboard-write";
pub const NOTIFICATIONS_ID: &str = "work-device-notifications";
pub const REMEMBER_IDENTITIES_ID: &str = "work-device-remember-identities";
pub const MIC_MUTE_ID: &str = "work-device-mic-mute";

pub fn show(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::columns(ui, |ui, side| {
        if side == 0 {
            show_peripherals(ui, work, intents);
        } else {
            show_clipboard(ui, work, intents);
        }
    });
}

fn host_supports(work: &WorkHostState, class: PeripheralClass) -> bool {
    match class {
        PeripheralClass::Microphone => work.capabilities.microphone,
        PeripheralClass::Tablet => work.capabilities.pen_input,
        PeripheralClass::SecurityKey => work.capabilities.security_key,
        _ => true,
    }
}

/// Why nothing of a class can be attached, if so.
fn refusal(work: &WorkHostState, class: PeripheralClass) -> Option<&'static str> {
    if !work.grants.has_peripheral(class) {
        Some(tr("No permission on this PC"))
    } else if host_supports(work, class) {
        None
    } else {
        Some(match class {
            PeripheralClass::Tablet => tr("Pen input unavailable on host"),
            PeripheralClass::SecurityKey => tr("Host verification pending"),
            _ => tr("Unavailable on host"),
        })
    }
}

fn show_peripherals(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("Devices"), &[]);
    let mut lines = Vec::new();
    if work.sharing_active || !work.viewers.is_empty() {
        lines.push(Line::plain(tr("Sharing active")).dot(*OK));
    }
    if work.any_recording_active() {
        lines.push(Line::plain(tr("Recording active")).dot(*ERROR));
    } else if work.microphone_attached() && work.device_settings.mic_muted {
        lines.push(Line::plain(tr("Microphone muted")).dot(*OUTLINE));
    }
    if !lines.is_empty() {
        rows::row(ui, "", &lines, &[]);
    }
    let mut not_granted = false;
    for class in PeripheralClass::ALL {
        not_granted |= !work.grants.has_peripheral(class);
        let mut none = true;
        for device in work.peripherals.iter().filter(|d| d.class == class) {
            none = false;
            show_device(ui, device, work, intents);
        }
        if none {
            let line = refusal(work, class).unwrap_or(if class == PeripheralClass::SecurityKey {
                tr("Only the device in control can use a security key. The second desktop asks for approval when an app needs one. USB forwarding stays separate.")
            } else {
                tr("No devices detected in this class.")
            });
            rows::row(ui, tr(class.label()), &[Line::facts(line)], &[]);
        }
    }
    if not_granted {
        rows::note_row(
            ui,
            tr("On the PC, open Second desktop → Device access and allow this type of device."),
        );
    }
    flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    switch(
        ui,
        REMEMBER_IDENTITIES_ID,
        tr("Remember approved peripheral identities (opt-in)"),
        work.device_settings.remember_identities_opt_in,
        work.grants.can_control(),
        tr("This device needs Control access on the PC."),
        intents,
        WorkIntent::SetRememberIdentitiesOptIn,
    );
}

/// The menu of a device's row.
pub(crate) fn device_menu_id(id: u64) -> Id {
    Id::unique(("work-peripheral-more", id))
}

fn show_device(
    ui: &mut Ui,
    device: &WorkPeripheralDevice,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let class = device.class;
    let label = tr(class.label());
    let granted = work.grants.has_peripheral(class);
    let is_mic = class == PeripheralClass::Microphone;
    let muted = is_mic && device.attached && work.device_settings.mic_muted;
    let recording =
        !muted && (device.active_recording || (device.attached && class.is_recording_class()));
    let (name, mut facts) = if device.name.is_empty() {
        (format!("{label} #{}", device.id), Vec::new())
    } else {
        (device.name.clone(), vec![label])
    };
    if device.attached {
        facts.push(tr("Attached"));
    }
    if muted {
        facts.push(tr("Muted"));
    } else if recording {
        facts.push(tr("Recording"));
    }
    if device.remembered {
        facts.push(tr("Remembered"));
    }
    let mut line = Line::facts(facts.join(" · "));
    if recording {
        line = line.dot(*ERROR);
    } else if device.attached {
        line = line.dot(*OK);
    }
    let mut lines = vec![line];
    lines.extend(refusal(work, class).map(Line::facts));

    let mut acts = Vec::new();
    let mute = (is_mic && device.attached && granted).then_some(acts.len());
    if mute.is_some() {
        let words = if muted { tr("Unmute") } else { tr("Mute") };
        acts.push(Act::new(Id::unique(MIC_MUTE_ID), words).icon(Icon::Mic));
    }
    // What is attached can be taken back even where the PC does not support it any more.
    let usable = granted && (device.attached || host_supports(work, class));
    let words = if device.attached {
        tr("Detach")
    } else {
        tr("Attach")
    };
    let toggle = acts.len();
    let id = Id::unique(("work-peripheral-toggle", device.id));
    acts.push(Act::new(id, words).enabled(usable));
    let menu = device_menu_id(device.id);
    let more = (work.device_settings.remember_identities_opt_in && granted).then_some(acts.len());
    if more.is_some() {
        acts.push(Act::lone(menu, Icon::Dots, tr("More")));
    }

    let used = rows::row(ui, &name, &lines, &acts);
    if used == Some(toggle) && usable {
        intents.push(WorkIntent::TogglePeripheral {
            peripheral_id: device.id,
            class,
            attach: !device.attached,
        });
    } else if used.is_some() && used == mute {
        intents.push(WorkIntent::ToggleMicrophoneMute);
    }
    if more.is_some() {
        let item = Item {
            key: "remember",
            icon: if device.remembered {
                Icon::Close
            } else {
                Icon::Check
            },
            words: if device.remembered {
                tr("Forget device")
            } else {
                tr("Remember device")
            },
        };
        if rows::menu(ui.ctx(), menu, used == more, &[item]).is_some() {
            intents.push(WorkIntent::SetPeripheralRemembered {
                peripheral_id: device.id,
                remembered: !device.remembered,
            });
        }
    }
}

fn show_clipboard(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    let settings = &work.device_settings;
    rows::heading(ui, tr("Clipboard"), &[]);
    switch(
        ui,
        CLIPBOARD_READ_ID,
        tr("Read the second desktop clipboard on this device"),
        settings.clipboard_read_enabled,
        work.grants.can_clipboard_read(),
        tr("Requires “Read clipboard” on the PC."),
        intents,
        WorkIntent::SetClipboardRead,
    );
    switch(
        ui,
        CLIPBOARD_WRITE_ID,
        tr("Send this device’s clipboard to the second desktop"),
        settings.clipboard_write_enabled,
        work.grants.can_clipboard_write(),
        tr("Requires “Write clipboard” on the PC."),
        intents,
        WorkIntent::SetClipboardWrite,
    );
    let privacy = if settings.privacy_verified {
        tr("Clipboard privacy verified")
    } else {
        tr("Clipboard privacy unverified")
    };
    let images = if work.capabilities.clipboard_image {
        tr("RGBA images · 32 MiB")
    } else {
        tr("RGBA images unavailable on host")
    };
    let limits = format!("{} · {images}", tr("Text · 1 MiB"));
    let lines = [
        Line::state(settings.privacy_verified, privacy),
        Line::facts(limits),
    ];
    rows::row(ui, "", &lines, &[]);
    flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    switch(
        ui,
        NOTIFICATIONS_ID,
        tr("Second desktop notifications"),
        settings.notifications_enabled,
        work.grants.notifications,
        tr("Requires “Forward notifications” on the PC."),
        intents,
        WorkIntent::SetNotifications,
    );
}

/// A switch that the PC has to allow. Without its grant it is off, says why and does nothing.
#[allow(clippy::too_many_arguments)]
fn switch(
    ui: &mut Ui,
    id: &'static str,
    name: &str,
    on: bool,
    granted: bool,
    missing: &str,
    intents: &mut Vec<WorkIntent>,
    set: impl FnOnce(bool) -> WorkIntent,
) {
    let why = [Line::facts(missing)];
    let lines: &[Line] = if granted { &[] } else { &why };
    if rows::switch_row(ui, Id::unique(id), name, lines, granted && on, granted) {
        intents.push(set(!on));
    }
}
