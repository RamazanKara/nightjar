//! Pure `egui` stream overlay widgets (bitrate slider, guest management panel, USB device picker)
//! lifted out of `desktop-media::stream` and `desktop-media::usb` so `nightjar-desktop-media` has
//! zero `egui` dependency.

use std::time::{Duration, Instant};

use egui::Ui;
use nightjar_policy::http::{
    GUEST_CONTROLLER, GUEST_KEYBOARD_MOUSE, GUEST_VIEW, GuestAction, InviteCreated, SessionGuest,
    SessionGuests,
};

use crate::menu_style;
use crate::strings::{en, tr, trf};
use crate::ui::{Combo, Tone, clicked_for};

pub mod live_bitrate;

const MIN_KBPS: u32 = 500;
const MAX_KBPS: u32 = nightjar_policy::bitrate::MAX_BITRATE_KBPS;
const PYROWAVE_MAX_KBPS: u32 = nightjar_policy::pyrowave::MAX_RUNTIME_KBPS;
/// Each segment's top and step, in kbps: fine steps where a few Mbps matter, coarse ones above.
const SEGMENTS: [(u32, u32); 8] = [
    (5_000, 500),
    (20_000, 1_000),
    (50_000, 2_000),
    (100_000, 5_000),
    (200_000, 10_000),
    (400_000, 50_000),
    (800_000, 100_000),
    (2_000_000, 100_000),
];
/// Extended piecewise segments for PyroWave (up to 8 Gbps), preserving 1–200 Mbps step precision.
const PYROWAVE_SEGMENTS: [(u32, u32); 10] = [
    (5_000, 500),
    (20_000, 1_000),
    (50_000, 2_000),
    (100_000, 5_000),
    (200_000, 10_000),
    (400_000, 50_000),
    (800_000, 100_000),
    (2_000_000, 100_000),
    (4_000_000, 250_000),
    (8_000_000, 500_000),
];
/// iPhone Duo: where the bitrate sliders end, see [`slider_ceiling`].
const DUO_MAX_KBPS: u32 = 300_000;

/// The bitrate a slider ends at, for a codec that takes up to `codec_max`. On iPhone Duo that is
/// 300 Mbps, well past what Wi-Fi carries steadily: the rail is 150 points short, and at its end a
/// slip of the finger asked for the codec's 2 Gbps. A higher bitrate already set stays until it is
/// moved, and PyroWave, which needs such rates, keeps its own end.
pub fn slider_ceiling(ctx: &egui::Context, codec_max: u32, set_kbps: u32) -> u32 {
    if crate::ui::safe_area::duo(ctx).is_some() && codec_max <= MAX_KBPS {
        codec_max.min(DUO_MAX_KBPS.max(set_kbps))
    } else {
        codec_max
    }
}

/// The idle time after the last keyboard or gamepad step before the bitrate is sent.
pub const COMMIT_DELAY: Duration = Duration::from_millis(450);

fn segments_for(max_kbps: u32) -> &'static [(u32, u32)] {
    if max_kbps > MAX_KBPS {
        &PYROWAVE_SEGMENTS
    } else {
        &SEGMENTS
    }
}

fn ceiling_for(max_kbps: u32) -> u32 {
    if max_kbps > MAX_KBPS {
        max_kbps.min(PYROWAVE_MAX_KBPS)
    } else {
        max_kbps.clamp(MIN_KBPS, MAX_KBPS)
    }
}

/// How many steps a slider up to `max_kbps` has: its positions run from 0 to this. The last one is
/// `max_kbps` itself, also where that lies between two steps.
pub fn positions_for(max_kbps: u32) -> u32 {
    position_for(max_kbps, max_kbps).ceil() as u32
}

#[cfg(test)]
fn positions() -> u32 {
    positions_for(MAX_KBPS)
}

/// The slider position of a bitrate; values off the steps fall between them.
pub fn position(kbps: u32) -> f64 {
    position_for(kbps, MAX_KBPS)
}

/// [`position`] for a stream with ceiling `max_kbps` (2 Gbps standard, 8 Gbps PyroWave).
pub fn position_for(kbps: u32, max_kbps: u32) -> f64 {
    let ceiling = ceiling_for(max_kbps);
    let kbps = kbps.clamp(MIN_KBPS, ceiling);
    let (mut at, mut from) = (0.0, MIN_KBPS);
    for &(top, step) in segments_for(ceiling) {
        if kbps <= top {
            return at + f64::from(kbps - from) / f64::from(step);
        }
        at += f64::from((top - from) / step);
        from = top;
    }
    at
}

/// The bitrate at a slider position: a step at a whole position (the slider's own), in between
/// for a typed value off the steps.
pub fn kbps(position: f64) -> u32 {
    kbps_for(position, MAX_KBPS)
}

/// [`kbps`] for a stream with ceiling `max_kbps` (2 Gbps standard, 8 Gbps PyroWave).
pub fn kbps_for(position: f64, max_kbps: u32) -> u32 {
    let ceiling = ceiling_for(max_kbps);
    let position = position.clamp(0.0, f64::from(positions_for(ceiling)));
    let (mut start, mut from) = (0.0, MIN_KBPS);
    for &(top, step) in segments_for(ceiling) {
        let steps = f64::from((top - from) / step);
        if position <= start + steps {
            return (from + ((position - start) * f64::from(step)).round() as u32).min(ceiling);
        }
        start += steps;
        from = top;
    }
    ceiling
}

pub fn bitrate_label(kbps: u32) -> String {
    // At 1 Mbps and above show tenths, suppressing a trailing zero. Keep
    // all three digits at low rates so entering 755 kbps round-trips.
    let kbps = if kbps < 1000 {
        kbps
    } else {
        kbps.saturating_add(50) / 100 * 100
    };
    crate::strings::megabits(kbps)
}

/// Typed text: a number in Mbps, or with a kbps or Mbps suffix.
pub fn parse_bitrate(text: &str) -> Option<u32> {
    parse_bitrate_for(text, MAX_KBPS)
}

/// [`parse_bitrate`] clamped to `MIN_KBPS..=max_kbps`.
pub fn parse_bitrate_for(text: &str, max_kbps: u32) -> Option<u32> {
    let ceiling = ceiling_for(max_kbps);
    let text = text.trim().to_lowercase().replace(',', ".");
    let (number, scale) = if let Some(n) = text.strip_suffix("kbps") {
        (n, 1.0)
    } else {
        let unit = trf("{} Mbps", &[&""]).trim().to_lowercase();
        let number = text
            .strip_suffix("mbps")
            .or_else(|| text.strip_suffix(&unit));
        (number.unwrap_or(&text), 1000.0)
    };
    let value = number
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)?
        * scale;
    Some((value.round() as u32).clamp(MIN_KBPS, ceiling))
}

/// When the slider's bitrate goes out: on release after a drag at once, after keyboard or
/// gamepad steps once they stop for [`COMMIT_DELAY`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scrub {
    pub changed_at: Option<Instant>,
}

impl Scrub {
    /// Whether to send now.
    pub fn step(&mut self, changed: bool, dragging: bool, released: bool, now: Instant) -> bool {
        if changed {
            self.changed_at = Some(now);
        }
        let due = released
            || (!dragging
                && self
                    .changed_at
                    .is_some_and(|at| now.duration_since(at) >= COMMIT_DELAY));
        due && self.changed_at.take().is_some()
    }
}

/// The bitrate slider. `value` (kbps) follows it; true when the new value should be sent.
pub fn bitrate_slider(ui: &mut egui::Ui, value: &mut u32, enabled: bool) -> bool {
    bitrate_slider_inner(ui, value, MAX_KBPS, enabled, true, false)
}

/// Compact bitrate slider without a leading "Bitrate" label (for wide cards whose own header
/// already titles the control).
pub fn bitrate_slider_bar(ui: &mut egui::Ui, value: &mut u32, enabled: bool) -> bool {
    bitrate_slider_inner(ui, value, MAX_KBPS, enabled, false, false)
}

/// [`bitrate_slider_bar`] with an explicit codec ceiling (e.g. 2 Gbps standard, 8 Gbps PyroWave).
pub fn bitrate_slider_bar_for(
    ui: &mut egui::Ui,
    value: &mut u32,
    max_kbps: u32,
    enabled: bool,
    focus_first: bool,
) -> bool {
    bitrate_slider_inner(ui, value, max_kbps, enabled, false, focus_first)
}

/// The bitrate on the Control Center's tuning line ([`crate::ui::control_center::scale`]). `auto` is whether
/// it is chosen by itself, where it can be. Answers whether the new value should be sent, and whether Auto was
/// pressed.
pub fn bitrate_on_line(
    ui: &mut egui::Ui,
    value: &mut u32,
    max_kbps: u32,
    enabled: bool,
    auto: Option<bool>,
    auto_enabled: bool,
    focus_first: bool,
) -> (bool, bool) {
    let shown = bitrate_label(*value);
    let mut toggled = false;
    let send = scrubbed(ui, value, max_kbps, enabled, false, |ui, at, steps| {
        let scale = crate::ui::control_center::Scale {
            label: tr("Bitrate"),
            shown: &shown,
            last: steps.last(),
            auto,
            auto_enabled,
            enabled,
            focus_first,
        };
        let (slider, pressed) = crate::ui::control_center::scale(ui, at, &scale);
        toggled = pressed;
        slider
    });
    (send && !toggled, toggled)
}

fn bitrate_slider_inner(
    ui: &mut egui::Ui,
    value: &mut u32,
    max_kbps: u32,
    enabled: bool,
    show_label: bool,
    focus_first: bool,
) -> bool {
    let draw = |ui: &mut egui::Ui, at: &mut f64, steps: Steps| {
        ui.horizontal(|ui| {
            if show_label {
                ui.add_space(menu_style::PAD);
                ui.label(tr("Bitrate"));
            }
            ui.add_enabled_ui(enabled, |ui| {
                crate::theme::column_slider(
                    ui,
                    at,
                    0.0..=steps.last(),
                    1.0,
                    |at| trf("{} Mbps", &[&steps.mbps(at)]),
                    |rail| rail.step_by(1.0).clamping(egui::SliderClamping::Edits),
                    |field| {
                        field
                            .speed(0.25)
                            .suffix(" Mbps")
                            .custom_formatter(move |at, _| steps.mbps(at).to_string())
                            .custom_parser(move |text| {
                                parse_bitrate_for(text, steps.ceiling)
                                    .map(|k| position_for(k, steps.ceiling))
                            })
                    },
                )
            })
            .inner
        })
        .inner
    };
    scrubbed(ui, value, max_kbps, enabled, focus_first, draw)
}

/// The steps of a bitrate slider.
#[derive(Clone, Copy)]
struct Steps {
    /// The bitrate as it was, and where on the steps that is. It stays exact until an edit: rounding on
    /// display would repeatedly send the PC's own answer back, and would swallow a typed change to the
    /// nearest whole step.
    held: u32,
    before: f64,
    ceiling: u32,
}

impl Steps {
    fn last(self) -> f64 {
        f64::from(positions_for(self.ceiling))
    }

    fn mbps(self, at: f64) -> f64 {
        f64::from(if at == self.before {
            self.held
        } else {
            kbps_for(at, self.ceiling)
        }) / 1000.0
    }
}

/// Moves `value` with the slider that `draw` shows along its steps; true when the new value should be sent.
fn scrubbed(
    ui: &mut egui::Ui,
    value: &mut u32,
    max_kbps: u32,
    enabled: bool,
    focus_first: bool,
    draw: impl FnOnce(&mut egui::Ui, &mut f64, Steps) -> egui::Response,
) -> bool {
    let ceiling = ceiling_for(max_kbps);
    let before = position_for(*value, ceiling);
    let mut at = before;
    let steps = Steps {
        held: *value,
        before,
        ceiling,
    };
    let response = draw(ui, &mut at, steps);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(tr("Bitrate")));
    if focus_first && enabled {
        response.request_focus();
    }
    if at != before {
        *value = kbps_for(at, ceiling);
    }
    let mut scrub = ui
        .data(|d| d.get_temp::<Scrub>(scrub_id()))
        .unwrap_or_default();
    let send = scrub.step(
        at != before,
        response.dragged(),
        response.drag_stopped(),
        Instant::now(),
    );
    if scrub.changed_at.is_some() {
        ui.ctx().request_repaint_after(COMMIT_DELAY);
    }
    ui.data_mut(|d| d.insert_temp(scrub_id(), scrub));
    send && enabled
}

/// One slider is shown at a time (HTTP or 0x553C), so its wait is kept under one id that
/// `settle_bitrate_slider` finds after the menu closed.
fn scrub_id() -> egui::Id {
    egui::Id::unique("bitrate-slider-scrub")
}

/// Whether a slider change was still waiting for [`COMMIT_DELAY`]; it no longer waits after this.
pub fn take_pending_bitrate_slider(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<Scrub>(scrub_id()))
        .is_some_and(|scrub| scrub.changed_at.is_some())
}

/// What a permission string means for the user.
pub fn permission_label(permission: &str) -> &'static str {
    match permission {
        GUEST_VIEW => tr("View only"),
        GUEST_KEYBOARD_MOUSE => tr("Controller, keyboard and mouse"),
        _ => tr("Controller"),
    }
}

/// What else is so about a guest now: it holds the keyboard, it is away.
fn guest_facts(read: &SessionGuests, guest: &SessionGuest) -> Vec<&'static str> {
    let mut facts = Vec::new();
    if read.keyboard_mouse == Some(guest.id) {
        facts.push(tr("has the keyboard"));
    }
    if !guest.streaming {
        facts.push(tr("away"));
    }
    facts
}

/// One guest's line: its name, what it may do, the keyboard if it holds it, and away.
pub fn guest_line(read: &SessionGuests, guest: &SessionGuest) -> String {
    let mut parts = vec![guest.name.as_str(), permission_label(&guest.permission)];
    parts.extend(guest_facts(read, guest));
    parts.join(" · ")
}

/// Invite status shown inside the Guests section of the stream menu.
#[derive(Clone, Debug)]
pub enum GuestsInviteView<'a> {
    None,
    Making,
    Made(&'a InviteCreated),
}

/// Action clicked by the user inside the Guests stream-menu section.
#[derive(Clone, Debug)]
pub enum GuestUiAction {
    Guest(GuestAction),
    CreateInvite,
    ResetInvite,
    Toast(&'static str),
}

/// Draws the Guests section inside the stream menu without coupling to `Streaming`.
pub fn show_guests(
    ui: &mut Ui,
    read: &SessionGuests,
    may_invite: bool,
    invite: GuestsInviteView<'_>,
) -> Vec<GuestUiAction> {
    let mut actions = Vec::new();
    // Opened for a join request, nothing has the focus yet: Let in takes it, as on Android.
    let mut focus_first = ui.ctx().memory(|m| m.focused().is_none());
    for request in &read.waiting {
        menu_style::name(ui, &trf("{} wants to join your game", &[&request.name]));
        menu_style::buttons(ui, |ui| {
            let let_in = menu_style::small_button(ui, tr("Let in"), Tone::Primary);
            if std::mem::take(&mut focus_first) {
                let_in.request_focus();
            }
            if clicked_for(&let_in, ("let-in", request.id)) {
                actions.push(GuestUiAction::Guest(GuestAction::Approve {
                    id: request.id,
                    permission: None,
                }));
            }
            let deny = menu_style::button(ui, tr("Deny"));
            if clicked_for(&deny, ("deny", request.id)) {
                actions.push(GuestUiAction::Guest(GuestAction::Deny(request.id)));
            }
        });
    }
    if read.guests.is_empty() && read.waiting.is_empty() {
        menu_style::note(ui, tr("Nobody has joined your game"));
    }
    for guest in &read.guests {
        guest_rows(ui, read, guest, &mut actions);
    }
    if may_invite {
        ui.add_space(crate::theme::space::S);
        match invite {
            GuestsInviteView::None => {
                menu_style::buttons(ui, |ui| {
                    if menu_style::button(ui, tr("Invite a friend over the internet")).clicked() {
                        actions.push(GuestUiAction::CreateInvite);
                    }
                });
            }
            GuestsInviteView::Making => menu_style::note(ui, tr("Making an invite…")),
            GuestsInviteView::Made(made) => {
                menu_style::note(
                    ui,
                    tr(
                        "Send this invite to one person. It pairs their Nightjar as a guest once, and works for a day.",
                    ),
                );
                let message = trf(
                    "Join my game with Nightjar: open this link in Nightjar, or copy it and paste it under Add PC.\n{}",
                    &[&made.link],
                );
                menu_style::buttons(ui, |ui| {
                    if menu_style::button(ui, tr("Copy invite")).clicked() {
                        ui.ctx().copy_text(message);
                        actions.push(GuestUiAction::Toast(en("Invite copied")));
                    }
                    if menu_style::button(ui, tr("New invite")).clicked() {
                        actions.push(GuestUiAction::ResetInvite);
                    }
                });
            }
        }
    }
    actions
}

/// One guest: the name and what is so about it, what it may do as a list, and what can be done.
fn guest_rows(
    ui: &mut Ui,
    read: &SessionGuests,
    guest: &SessionGuest,
    actions: &mut Vec<GuestUiAction>,
) {
    menu_style::name(ui, &guest.name);
    let facts = guest_facts(read, guest);
    if !facts.is_empty() {
        menu_style::note(ui, &facts.join(" · "));
    }
    menu_style::buttons(ui, |ui| {
        let width = ui.available_width();
        let mut picked = None;
        let list = Combo::from_id_salt(("guest-permission", guest.id))
            .width(width)
            .selected_text(permission_label(&guest.permission))
            .show_ui(ui, |ui| {
                for permission in [GUEST_VIEW, GUEST_CONTROLLER, GUEST_KEYBOARD_MOUSE] {
                    let current = permission == guest.permission;
                    if ui
                        .selectable_label(current, permission_label(permission))
                        .clicked()
                        && !current
                    {
                        picked = Some(permission);
                    }
                }
            });
        let line = guest_line(read, guest);
        crate::ui::name_for_readers(ui, &list.response, &line, "");
        if let Some(permission) = picked {
            actions.push(GuestUiAction::Guest(GuestAction::Permission {
                id: guest.id,
                permission: permission.to_owned(),
            }));
        }
        if guest.permission == GUEST_KEYBOARD_MOUSE && guest.streaming {
            if read.keyboard_mouse == Some(guest.id) {
                let take = menu_style::button(ui, tr("Take back keyboard"));
                if clicked_for(&take, ("take-keyboard", guest.id)) {
                    actions.push(GuestUiAction::Guest(GuestAction::KeyboardMouse(None)));
                }
            } else {
                let give = menu_style::button(ui, tr("Give keyboard"));
                if clicked_for(&give, ("give-keyboard", guest.id)) {
                    actions.push(GuestUiAction::Guest(GuestAction::KeyboardMouse(Some(
                        guest.id,
                    ))));
                }
            }
        }
        let kick = menu_style::button(ui, tr("Kick"));
        if clicked_for(&kick, ("kick", guest.id)) {
            actions.push(GuestUiAction::Guest(GuestAction::Kick(guest.id)));
        }
        let block = menu_style::small_button(ui, tr("Block"), Tone::Danger);
        if clicked_for(&block, ("block", guest.id)) {
            actions.push(GuestUiAction::Guest(GuestAction::Revoke(guest.id)));
        }
    });
}

/// Pure UI view of one plugged-in USB device.
#[derive(Clone, Debug)]
pub struct UsbDeviceView {
    pub busid: String,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub blocked_message: Option<String>,
    /// Windows has another driver on it and usbipd-win lists it: it may go through usbipd-win.
    pub usbipd: bool,
    pub can_auto: bool,
    pub auto_on: bool,
    pub ignored: bool,
    pub opening: bool,
    pub active: Option<(u32, String)>,
}

/// Pure UI view of a finished/failed USB attachment notice.
#[derive(Clone, Debug)]
pub struct UsbFailedAttachment {
    pub busid: String,
    pub name: String,
    pub phase_label: String,
}

/// Pure UI view of the stream menu's USB section.
#[derive(Clone, Debug, Default)]
pub struct UsbPanelView {
    pub devices: Vec<UsbDeviceView>,
    pub failed_attachments: Vec<UsbFailedAttachment>,
    pub error: Option<String>,
    /// The shares Nightjar left in usbipd-win when it stopped, and whether they are being given back.
    pub usbipd_left: usize,
    pub usbipd_giving_back: bool,
    /// macOS: Nightjar's USB helper is installed, which takes the devices the user allowed it
    /// without a password, and whether it is being removed.
    pub helper_installed: bool,
    pub helper_removing: bool,
}

/// Action triggered by the stream menu's USB section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbUiAction {
    Refresh,
    Attach(String),
    /// Forward through usbipd-win, which the user asked for on a device another driver has.
    AttachUsbipd(String),
    Detach(u32),
    SetAuto(String, bool),
    SetIgnored(String, bool),
    /// Give back what Nightjar left shared in usbipd-win (Windows asks for administrator rights).
    GiveBackUsbipd,
    /// Remove Nightjar's USB helper and the devices it was allowed (macOS asks for an
    /// administrator's password).
    RemoveHelper,
}

/// The stream controls' USB section when the setting is on but the PC offers nothing: why.
pub fn usb_show_refusal(ui: &mut egui::Ui, why: &str) {
    menu_style::name(ui, tr("USB devices"));
    menu_style::problem(ui, tr(why));
}

/// Devices usbipd-win still lends to the PC since Nightjar closed: a notice on the page and the
/// row that gives them back. Nothing while there are none. Answers whether that row was chosen.
pub fn usb_leftover_notice(ui: &mut egui::Ui, left: usize, giving_back: bool) -> bool {
    if left == 0 {
        return false;
    }
    crate::ui::control_center_cards::notice_row(
        ui,
        &trf(
            "Still shared through usbipd-win since Nightjar closed: {}",
            &[&left],
        ),
    );
    if giving_back {
        menu_style::note(ui, tr("Giving back…"));
        return false;
    }
    menu_style::action(
        ui,
        crate::glyphs::Icon::Usb,
        tr("Give back to Windows"),
        None,
    )
    .clicked()
}

/// The stream controls' USB section rendered from a pure `UsbPanelView`.
pub fn usb_show(ui: &mut egui::Ui, view: &UsbPanelView) -> Vec<UsbUiAction> {
    let mut actions = Vec::new();
    let mut visible: Vec<&UsbDeviceView> = view.devices.iter().filter(|d| !d.ignored).collect();
    // Keep Detach close at hand, then remembered models, retaining name order within groups.
    visible.sort_by_key(|d| (d.active.is_none(), !d.opening, !d.auto_on));
    let hidden: Vec<&UsbDeviceView> = view.devices.iter().filter(|d| d.ignored).collect();
    if view.devices.is_empty() {
        menu_style::note(ui, tr("No USB devices are plugged in here."));
    } else if visible.is_empty() {
        menu_style::note(ui, tr("All plugged-in USB devices are hidden."));
    }
    menu_style::buttons(ui, |ui| {
        if menu_style::button(ui, tr("Refresh")).clicked() {
            actions.push(UsbUiAction::Refresh);
        }
    });
    for device in visible {
        usb_device(ui, device, &mut actions);
    }
    if !hidden.is_empty() {
        let label = trf("Hidden devices ({})", &[&hidden.len()]);
        menu_style::fold(ui, "usb-hidden", &label, |ui| {
            for device in hidden {
                menu_style::name(ui, &device.name);
                menu_style::note(ui, &format!("{:04x}:{:04x}", device.vid, device.pid));
                menu_style::buttons(ui, |ui| {
                    let show = menu_style::button(ui, tr("Show"));
                    if clicked_for(&show, ("usb-show", &device.busid, device.vid, device.pid)) {
                        actions.push(UsbUiAction::SetIgnored(device.busid.clone(), false));
                    }
                });
            }
        });
    }
    if usb_leftover_notice(ui, view.usbipd_left, view.usbipd_giving_back) {
        actions.push(UsbUiAction::GiveBackUsbipd);
    }
    for failed in &view.failed_attachments {
        menu_style::problem(ui, &format!("{}: {}", failed.name, failed.phase_label));
    }
    if let Some(error) = &view.error {
        menu_style::problem(ui, error);
    }
    if view.helper_removing && view.helper_installed {
        menu_style::note(ui, tr("Waiting for your password"));
    } else if view.helper_installed {
        menu_style::buttons(ui, |ui| {
            if menu_style::button(ui, tr("Remove the USB helper"))
                .on_hover_text(tr("Nightjar’s USB helper takes the devices you allowed from macOS without asking for your password. Removing it forgets them, and takes your password."))
                .clicked()
            {
                actions.push(UsbUiAction::RemoveHelper);
            }
        });
    }
    actions
}

/// One plugged-in device: its name, what the system calls it and how it stands, and what can be done.
fn usb_device(ui: &mut egui::Ui, device: &UsbDeviceView, actions: &mut Vec<UsbUiAction>) {
    menu_style::name(ui, &device.name);
    let identity = (&device.busid, device.vid, device.pid);
    let phase = if device.opening {
        Some(tr("Connecting"))
    } else {
        device.active.as_ref().map(|(_, phase)| phase.as_str())
    };
    let mut facts = format!("{:04x}:{:04x} · {}", device.vid, device.pid, device.busid);
    if let Some(phase) = phase {
        facts = format!("{phase} · {facts}");
    }
    menu_style::note(ui, &facts);
    if let Some(blocked) = device.blocked_message.as_ref().filter(|_| phase.is_none()) {
        menu_style::problem(ui, blocked);
    }
    if device.can_auto {
        let mut on = device.auto_on;
        // The whole row takes the switch's press, so it is known by its device, not its place.
        let id = egui::Id::unique(("usb-auto", identity));
        if ui
            .scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                menu_style::switch(
                    ui,
                    crate::glyphs::Icon::Usb,
                    tr("Automatically forward all devices of this model"),
                    &mut on,
                )
                .changed()
            })
            .inner
        {
            actions.push(UsbUiAction::SetAuto(device.busid.clone(), on));
        }
    }
    if device.opening {
        return;
    }
    menu_style::buttons(ui, |ui| {
        match (&device.active, device.blocked_message.is_some()) {
            (Some((request_id, _)), _) => {
                let detach = menu_style::button(ui, tr("Detach"));
                if clicked_for(&detach, ("usb-detach", *request_id)) {
                    actions.push(UsbUiAction::Detach(*request_id));
                }
            }
            (None, true) if device.usbipd => {
                let forward = menu_style::button(ui, tr("Forward with usbipd-win"))
                    .on_hover_text(tr("Windows keeps its own driver on the device: usbipd-win lends it to the PC while it is attached. Windows asks for administrator rights to share it, and again to stop."));
                if clicked_for(&forward, ("usb-forward", identity)) {
                    actions.push(UsbUiAction::AttachUsbipd(device.busid.clone()));
                }
            }
            (None, blocked) => {
                let attach = ui
                    .add_enabled_ui(!blocked, |ui| menu_style::button(ui, tr("Attach")))
                    .inner;
                if clicked_for(&attach, ("usb-attach", identity)) {
                    actions.push(UsbUiAction::Attach(device.busid.clone()));
                }
            }
        }
        let hide = menu_style::button(ui, tr("Hide"))
            .on_hover_text(tr("Never offer this USB device model for forwarding."));
        if clicked_for(&hide, ("usb-hide", identity)) {
            actions.push(UsbUiAction::SetIgnored(device.busid.clone(), true));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_matches_v_plus_and_round_trips() {
        assert_eq!(positions(), 9 + 15 + 15 + 10 + 10 + 4 + 4 + 12);
        assert_eq!(kbps(0.0), 500);
        assert_eq!(kbps(9.0), 5_000);
        assert_eq!(kbps(24.0), 20_000);
        assert_eq!(kbps(f64::from(positions())), 2_000_000);
        assert_eq!(kbps(-3.0), 500);
        assert_eq!(kbps(1e9), 2_000_000);
        let mut previous = 0;
        for at in 0..=positions() {
            let k = kbps(f64::from(at));
            assert!(k > previous, "{at}: {k} after {previous}");
            assert_eq!(position(k), f64::from(at), "{k} kbps");
            previous = k;
        }
        assert_eq!(
            position(1_500_000).fract(),
            0.0,
            "1.5 Gbps sits on an exact slider step"
        );
        assert_eq!(
            position(2_500_000),
            f64::from(positions()),
            "a bitrate above the ceiling sits at the end"
        );
        assert_eq!(position(5_500), 9.5, "between steps");
        assert_eq!(kbps(9.5), 5_500, "a typed value off the steps is kept");
    }

    #[test]
    fn typed_values_and_labels() {
        assert_eq!(parse_bitrate("50"), Some(50_000));
        assert_eq!(parse_bitrate(" 2,5 Mbps"), Some(2_500));
        assert_eq!(parse_bitrate("750 kbps"), Some(750));
        assert_eq!(parse_bitrate("10 kbps"), Some(500), "clamped to the range");
        assert_eq!(parse_bitrate("fast"), None);
        assert_eq!(parse_bitrate("-4"), None);
        assert_eq!(bitrate_label(800), "0.8 Mbps");
        assert_eq!(bitrate_label(755), "0.755 Mbps");
        assert_eq!(bitrate_label(1_500), "1.5 Mbps");
        assert_eq!(bitrate_label(150_000), "150 Mbps");
        // PyroWave extended range up to 8 Gbps preserves 0.5–2000 Mbps positions and round-trips cleanly.
        let pyro_max = nightjar_policy::pyrowave::MAX_RUNTIME_KBPS;
        assert_eq!(position_for(200_000, pyro_max), position(200_000));
        assert_eq!(position_for(2_000_000, pyro_max), position(2_000_000));
        assert_eq!(parse_bitrate_for("2830 Mbps", pyro_max), Some(2_830_000));
        assert_eq!(parse_bitrate_for("8000", pyro_max), Some(8_000_000));
        assert_eq!(parse_bitrate_for("12000", pyro_max), Some(8_000_000));
        assert_eq!(
            parse_bitrate("5000"),
            Some(2_000_000),
            "standard codecs stay capped at 2 Gbps"
        );
        let mut prev = 0;
        for at in 0..=positions_for(pyro_max) {
            let k = kbps_for(f64::from(at), pyro_max);
            assert!(k > prev, "{at}: {k} after {prev}");
            assert_eq!(position_for(k, pyro_max), f64::from(at), "{k} kbps");
            prev = k;
        }
        assert_eq!(prev, pyro_max);
    }

    #[test]
    fn a_drag_sends_on_release_and_steps_after_a_pause() {
        let now = Instant::now();
        let mut scrub = Scrub::default();
        assert!(!scrub.step(true, true, false, now), "not while dragging");
        assert!(
            !scrub.step(false, true, false, now + Duration::from_secs(2)),
            "nor while held still"
        );
        assert!(
            scrub.step(false, false, true, now + Duration::from_secs(2)),
            "on release"
        );
        assert!(
            !scrub.step(false, false, true, now),
            "a release without a change sends nothing"
        );

        assert!(!scrub.step(true, false, false, now), "a key step waits");
        assert!(!scrub.step(true, false, false, now + Duration::from_millis(300)));
        assert!(
            !scrub.step(false, false, false, now + Duration::from_millis(700)),
            "450 ms after the last step only"
        );
        assert!(scrub.step(false, false, false, now + Duration::from_millis(750)));
        assert!(
            !scrub.step(false, false, false, now + Duration::from_secs(5)),
            "once"
        );
    }

    /// A stream with a limit for mobile data, or an iPhone Duo: the thumb reaches the slider's end.
    #[test]
    fn the_bitrate_slider_ends_at_its_ceiling() {
        for (ceiling, positions) in [(5000, 9), (12_345, 17), (300_000, 61), (100, 0)] {
            assert_eq!(positions_for(ceiling), positions, "{ceiling}");
            let end = kbps_for(f64::from(positions), ceiling);
            assert_eq!(end, ceiling.max(MIN_KBPS));
            assert!(positions == 0 || kbps_for(f64::from(positions - 1), ceiling) < ceiling);
        }
    }

    #[test]
    fn only_an_iphone_duos_bitrate_slider_ends_at_300_mbps() {
        use crate::ui::safe_area::{Duo, MobileContext, set_mobile_context};
        let ctx = egui::Context::default();
        assert_eq!(slider_ceiling(&ctx, MAX_KBPS, 80_000), MAX_KBPS);
        set_mobile_context(
            &ctx,
            MobileContext {
                duo: Some(Duo::default()),
                ..MobileContext::default()
            },
        );
        assert_eq!(slider_ceiling(&ctx, MAX_KBPS, 80_000), 300_000);
        assert_eq!(
            slider_ceiling(&ctx, MAX_KBPS, MAX_KBPS),
            MAX_KBPS,
            "a bitrate already set is not lowered by looking at it"
        );
        assert_eq!(
            slider_ceiling(&ctx, PYROWAVE_MAX_KBPS, 80_000),
            PYROWAVE_MAX_KBPS
        );
    }

    /// The PC answered 350 Mbps with 349,999 kbps: the slider's rounding was sent as a new change every
    /// half second, for as long as the Control Center was open.
    #[test]
    fn a_bitrate_between_two_steps_is_not_changed_by_showing_it() {
        assert_eq!(bitrate_label(349_999), "350 Mbps");
        for held in [349_999, 12_500, 20_000] {
            let ctx = egui::Context::default();
            let mut value = held;
            let mut frame = |events: Vec<egui::Event>| {
                let mut sent = false;
                ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        sent =
                            bitrate_slider_bar_for(ui, &mut value, PYROWAVE_MAX_KBPS, true, false);
                    },
                )
                .textures_delta
                .clear();
                (value, sent)
            };
            for _ in 0..3 {
                assert_eq!(frame(Vec::new()), (held, false));
            }
            let key = |key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            };
            frame(vec![key(egui::Key::Tab)]);
            let (moved, _) = frame(vec![key(egui::Key::ArrowRight)]);
            assert!(moved > held, "a step still moves it: {moved}");
            assert!(take_pending_bitrate_slider(&ctx));
        }
    }

    #[test]
    fn precise_entry_accepts_the_nearest_step_without_rounding_on_focus() {
        let ctx = egui::Context::default();
        let mut rate = 23_456;
        let mut frame = |events, first| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    bitrate_slider_bar_for(ui, &mut rate, MAX_KBPS, true, first);
                },
            )
            .textures_delta
            .clear();
            rate
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        assert_eq!(frame(vec![], true), 23_456);
        assert_eq!(frame(vec![key(egui::Key::Tab)], false), 23_456);
        assert_eq!(frame(vec![], false), 23_456);
        assert!(!take_pending_bitrate_slider(&ctx));
        assert_eq!(frame(vec![egui::Event::Text("24".into())], false), 24_000);
        assert_eq!(frame(vec![key(egui::Key::Enter)], false), 24_000);
        assert!(take_pending_bitrate_slider(&ctx));
    }

    #[test]
    fn quality_gives_the_slider_focus_only_when_it_can_change_the_rate() {
        for enabled in [true, false] {
            let ctx = egui::Context::default();
            let mut rate = 23_456;
            for first in [true, false] {
                ctx.run_ui(Default::default(), |ui| {
                    assert!(!bitrate_slider_bar_for(
                        ui, &mut rate, MAX_KBPS, enabled, first
                    ));
                })
                .textures_delta
                .clear();
            }
            assert_eq!(ctx.memory(|m| m.focused().is_some()), enabled);
            assert_eq!(rate, 23_456);
            assert!(!take_pending_bitrate_slider(&ctx));
        }
    }

    #[test]
    fn a_step_still_waiting_when_the_menu_closes_is_found_once() {
        let ctx = egui::Context::default();
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let (mut value, mut sent) = (20_000, false);
        for events in [vec![key(egui::Key::Tab)], vec![key(egui::Key::ArrowRight)]] {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| sent |= bitrate_slider(ui, &mut value, true),
            )
            .textures_delta
            .clear();
        }
        assert_eq!(value, 22_000, "one step up");
        assert!(!sent, "a key step waits");
        // The menu closed before the wait was over: the change is found, and only once.
        assert!(take_pending_bitrate_slider(&ctx));
        assert!(!take_pending_bitrate_slider(&ctx));
    }

    /// The stream menu's trap (nightjar#61): from the row below, Up landed in the slider's number
    /// box and every further Up raised the bitrate. Up and Down now pass the row, Left and Right step.
    #[test]
    fn up_and_down_pass_the_bitrate_row_without_changing_it() {
        let ctx = egui::Context::default();
        let (mut value, mut ids, mut time) = (20_000, [egui::Id::NULL; 2], 0.0);
        let mut frame = |events: Vec<egui::Event>, value: &mut u32| {
            time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            // Full-width rows, as the menu's are, so the bitrate row lies on the way up.
            let row = |text| egui::Button::new(text).min_size(egui::vec2(560.0, 30.0));
            ctx.run_ui(input, |ui| {
                ids[0] = ui.add(row("above")).id;
                bitrate_slider(ui, value, true);
                ids[1] = ui.add(row("below")).id;
            })
            .textures_delta
            .clear();
            ids
        };
        let ids = frame(Vec::new(), &mut value);
        ctx.memory_mut(|m| m.request_focus(ids[1]));
        frame(Vec::new(), &mut value);
        frame(Vec::new(), &mut value);
        assert_eq!(ctx.memory(|m| m.focused()), Some(ids[1]));
        let tap = |key| {
            vec![
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                },
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: Default::default(),
                },
            ]
        };
        let mut press = |key, value: &mut u32| {
            frame(tap(key), value);
            frame(Vec::new(), value);
            ctx.memory(|m| m.focused())
        };
        let on_row = press(egui::Key::ArrowUp, &mut value);
        assert!(
            on_row.is_some_and(|id| !ids.contains(&id)),
            "Up from below reaches the bitrate row: {on_row:?} {ids:?}"
        );
        assert_eq!(value, 20_000, "reaching it changes nothing");
        assert_eq!(
            press(egui::Key::ArrowRight, &mut value),
            on_row,
            "Right steps in place"
        );
        assert_ne!(value, 20_000, "Right steps the bitrate");
        let stepped = value;
        let up = press(egui::Key::ArrowUp, &mut value);
        assert!(
            up == Some(ids[0]) || up.is_some_and(|id| id != on_row.unwrap() && id != ids[1]),
            "Up leaves the box: {up:?}"
        );
        assert_eq!(value, stepped, "Up does not step");
        // Up again ends above the row, wherever the row's two stops are.
        let top = if up == Some(ids[0]) {
            up
        } else {
            press(egui::Key::ArrowUp, &mut value)
        };
        assert_eq!(top, Some(ids[0]), "never stuck on the row");
        assert_eq!(value, stepped);
    }

    #[test]
    fn guest_line_names_the_keyboard_and_away() {
        let mut list = SessionGuests {
            manage: true,
            ..Default::default()
        };
        list.keyboard_mouse = Some(2);
        let guest = SessionGuest {
            id: 2,
            name: "Phone".into(),
            permission: GUEST_KEYBOARD_MOUSE.into(),
            streaming: false,
            since: 0,
            expires: None,
        };
        assert_eq!(
            guest_line(&list, &guest),
            "Phone · Controller, keyboard and mouse · has the keyboard · away"
        );
    }

    /// Long USB device names, controls, and Spanish/German/Japanese errors wrap cleanly inside a
    /// narrow Control Center fold without expanding the enclosing group or pushing buttons off-screen
    /// (issue #217).
    #[test]
    fn usb_devices_wrap_inside_narrow_fold_without_horizontal_overflow() {
        use crate::strings::{Lang, with_lang};
        crate::theme::own_palette();
        let panel = UsbPanelView {
            devices: vec![
                UsbDeviceView {
                    busid: "3-2".into(),
                    vid: 0x054c,
                    pid: 0x0ce6,
                    name: "Sony Interactive Entertainment DualSense Wireless Controller".into(),
                    blocked_message: Some(
                        "Reenviar este dispositivo necesita tu contraseña del sistema, pero no hay ningún indicador gráfico de contraseña disponible aquí."
                            .into(),
                    ),
                    usbipd: false,
                    can_auto: true,
                    auto_on: false,
                    ignored: false,
                    opening: false,
                    active: None,
                },
                UsbDeviceView {
                    busid: "1-4".into(),
                    vid: 0x045e,
                    pid: 0x02ea,
                    name: "Microsoft Corp. Xbox One S Controller".into(),
                    blocked_message: Some("Another driver holds this device.".into()),
                    usbipd: true,
                    can_auto: true,
                    auto_on: true,
                    ignored: false,
                    opening: false,
                    active: None,
                },
                UsbDeviceView {
                    busid: "2-1".into(),
                    vid: 0x046d,
                    pid: 0xc52b,
                    name: "Logitech, Inc. Unifying Receiver".into(),
                    blocked_message: None,
                    usbipd: false,
                    can_auto: true,
                    auto_on: false,
                    ignored: false,
                    opening: false,
                    active: Some((7, "Attached".into())),
                },
            ],
            // macOS's row that removes the USB helper wraps with the rest.
            helper_installed: true,
            ..Default::default()
        };
        let drawer_w = 312.0f32;
        for lang in [Lang::Es, Lang::De, Lang::Ja] {
            with_lang(lang, || {
                let ctx = egui::Context::default();
                crate::theme::apply(&ctx);
                let mut group_rect = egui::Rect::NOTHING;
                let mut shapes = Vec::new();
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(360.0, 900.0),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        egui::Area::new(egui::Id::unique(("usb-wrap", lang)))
                            .fixed_pos(egui::Pos2::new(8.0, 8.0))
                            .show(ui.ctx(), |ui| {
                                ui.set_width(drawer_w);
                                ui.set_max_width(drawer_w);
                                group_rect = ui
                                    .scope(|ui| {
                                        crate::menu_style::group(ui, |ui| {
                                            egui::Frame::new()
                                                .inner_margin(egui::Margin { left: 42, right: 12, top: 4, bottom: 8 })
                                                .show(ui, |ui| {
                                                    let w = ui.available_width().max(40.0);
                                                    ui.set_width(w);
                                                    ui.set_max_width(w);
                                                    usb_show(ui, &panel);
                                                });
                                            crate::menu_style::note(
                                                ui,
                                                tr("Opening controller settings leaves the stream; the game keeps running on the PC."),
                                            );
                                        });
                                    })
                                    .response
                                    .rect;
                            });
                    });
                    output.textures_delta.clear();
                    shapes = output.shapes;
                }
                assert!(
                    group_rect.width() <= drawer_w + 1.0,
                    "{lang:?}: USB list expanded group past {drawer_w}: {group_rect:?}"
                );
                let mut text_count = 0usize;
                for clipped in &shapes {
                    if let egui::Shape::Text(text) = &clipped.shape {
                        text_count += 1;
                        let bounds = text.visual_bounding_rect();
                        assert!(
                            bounds.right() <= group_rect.right() + 1.0,
                            "{lang:?}: {:?} overflowed group right ({}): {bounds:?}",
                            text.galley.text(),
                            group_rect.right()
                        );
                    }
                }
                assert!(
                    text_count >= 8,
                    "{lang:?}: expected USB devices, controls and note to render ({text_count})"
                );
            });
        }
    }

    /// One frame of `draw`, with where each label was painted.
    fn frame<A>(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        mut draw: impl FnMut(&mut Ui) -> Vec<A>,
    ) -> (Vec<A>, Vec<(String, egui::Pos2)>) {
        fn labels(shape: &egui::Shape, into: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(t) => into.push((
                    t.galley.job.text.clone(),
                    t.galley.rect.translate(t.pos.to_vec2()).center(),
                )),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| labels(s, into)),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| actions = draw(ui));
        output.textures_delta.clear();
        let mut painted = Vec::new();
        output
            .shapes
            .iter()
            .for_each(|s| labels(&s.shape, &mut painted));
        (actions, painted)
    }

    fn press(at: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]
    }

    /// Presses the first `label` of `before` and lets go once `after` is drawn: what that does.
    fn pressed_across<A>(
        label: &str,
        mut before: impl FnMut(&mut Ui) -> Vec<A>,
        mut after: impl FnMut(&mut Ui) -> Vec<A>,
    ) -> Vec<A> {
        let ctx = egui::Context::default();
        frame(&ctx, vec![], &mut before);
        let (_, painted) = frame(&ctx, vec![], &mut before);
        let at = painted
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("no {label}: {painted:?}"))
            .1;
        frame(&ctx, press(at, true), &mut before);
        frame(&ctx, vec![], &mut after);
        frame(&ctx, press(at, false), &mut after).0
    }

    fn guests(waiting: &[u32], playing: &[u32]) -> SessionGuests {
        SessionGuests {
            manage: true,
            waiting: waiting
                .iter()
                .map(|&id| nightjar_policy::http::GuestRequest {
                    id,
                    name: format!("Friend {id}"),
                    seconds_left: 40,
                })
                .collect(),
            guests: playing
                .iter()
                .map(|&id| SessionGuest {
                    id,
                    name: format!("Guest {id}"),
                    permission: GUEST_CONTROLLER.into(),
                    streaming: true,
                    since: 0,
                    expires: None,
                })
                .collect(),
            ..Default::default()
        }
    }

    /// The PC's list changes while a button is held: the row that moved under the finger takes
    /// nothing of the press.
    #[test]
    fn a_press_never_lands_on_the_guest_who_moved_into_its_place() {
        let draw = |read: SessionGuests| {
            move |ui: &mut Ui| show_guests(ui, &read, false, GuestsInviteView::None)
        };
        for (label, before, after) in [
            ("Let in", guests(&[1, 2], &[]), guests(&[2], &[])),
            ("Deny", guests(&[1, 2], &[]), guests(&[2], &[])),
            ("Kick", guests(&[], &[1, 2]), guests(&[], &[2])),
            ("Block", guests(&[], &[1, 2]), guests(&[], &[2])),
        ] {
            let held = pressed_across(label, draw(before.clone()), draw(before.clone()));
            assert_eq!(held.len(), 1, "{label} on an unchanged list: {held:?}");
            let moved = pressed_across(label, draw(before), draw(after));
            assert!(moved.is_empty(), "{label}: {moved:?}");
        }
        // A controller's press in the frame the list changes: Let in has the focus by itself.
        let ctx = egui::Context::default();
        let both = guests(&[1, 2], &[]);
        for _ in 0..3 {
            frame(&ctx, vec![], draw(both.clone()));
        }
        let enter = vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }];
        let (moved, _) = frame(&ctx, enter.clone(), draw(guests(&[2], &[])));
        assert!(moved.is_empty(), "Enter: {moved:?}");
        // Seen there, it is the player's to answer.
        frame(&ctx, vec![], draw(guests(&[2], &[])));
        let (next, _) = frame(&ctx, enter, draw(guests(&[2], &[])));
        assert!(
            matches!(
                next[..],
                [GuestUiAction::Guest(GuestAction::Approve { id: 2, .. })]
            ),
            "{next:?}"
        );
    }

    /// A device unplugged while a button of another is held leaves that press with nobody.
    #[test]
    fn a_press_never_lands_on_the_usb_device_that_moved_into_its_place() {
        let device = |busid: &str| UsbDeviceView {
            busid: busid.into(),
            vid: 1,
            pid: 2,
            name: busid.into(),
            blocked_message: None,
            usbipd: false,
            can_auto: true,
            auto_on: false,
            ignored: false,
            opening: false,
            active: None,
        };
        let draw = |devices: Vec<UsbDeviceView>| {
            let view = UsbPanelView {
                devices,
                ..Default::default()
            };
            move |ui: &mut Ui| usb_show(ui, &view)
        };
        let two = vec![device("1-1"), device("1-2")];
        let mut replacement = two.clone();
        replacement[0].pid += 1;
        for label in ["Attach", "Hide", "Automatically forward all devices of this model"] {
            let held = pressed_across(label, draw(two.clone()), draw(two.clone()));
            assert_eq!(held.len(), 1, "{label} on an unchanged list: {held:?}");
            let moved = pressed_across(label, draw(two.clone()), draw(two[1..].to_vec()));
            assert!(moved.is_empty(), "{label}: {moved:?}");
            let swapped = pressed_across(label, draw(two.clone()), draw(replacement.clone()));
            assert!(swapped.is_empty(), "{label}: {swapped:?}");
        }
    }
}
