//! Per-controller Steam Controller (2026) state, input/battery report decoding, motion pacing,
//! trackpad contact cancellation, and host arrival announcement.

use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use nightjar_policy::sc26_hid::{
    self, AttributesBuilder, InputReport, TrackpadState, TrackpadTracker,
};
use rubylight_protocol::steam_controller::{
    LEFT_PAD_CLICK_FLAG, LEFT_TRIGGER_CLICK_FLAG, LI_CTYPE_STEAM, RIGHT_PAD_CLICK_FLAG,
    RIGHT_TRIGGER_CLICK_FLAG,
};
use sdl3_sys::everything::*;

use crate::gamepad::pad::TriggerElsewhere;
use crate::gamepad_types::{BUTTON_MAP, MAX_PADS, Mapping, PadSettings, invert};
use crate::usb_arbitration::PadIdentity;

use super::hid::{HidDevice, HidDeviceInfo};
use super::mapping::{
    init_and_probe, restore_lizard_mode, synth_axis_event, synth_button_event,
    trigger_u8_to_sdl_i16,
};
use super::{Sc26ChordState, moonlight_buttons_to_sdl_mask, sc26_arrival_spec, sc26_joystick_id};

pub(crate) struct Sc26Controller {
    /// The worker link this controller was announced on. Zero for synchronous HID.
    pub(super) link_id: u64,
    pub(super) info: HidDeviceInfo,
    /// Owned directly in synchronous test mode (`Sc26Manager::with_backend`); `None` in worker
    /// mode where the `nightjar-sc26` thread exclusively owns all HID handles and I/O.
    pub(super) device: Option<Box<dyn HidDevice>>,
    pub(crate) mapping: Mapping,
    pub(crate) settings: PadSettings,
    pub(crate) index: u8,
    pub(crate) sent_as: u8,
    /// `true` while the controller behind this handle sends state reports, over the cable
    /// (`0x1302`), Bluetooth (`0x1303`) or a receiver (`0x1304` or `0x1305`); `false` for a handle
    /// nothing reports on: an idle puck, a sleeping Bluetooth controller, one that fell silent.
    pub(crate) linked: bool,
    pub(crate) refused: bool,
    pub(crate) announced: bool,
    pub(super) needs_probe: bool,
    pub(super) seen_generation: u64,
    pub(super) attributes: AttributesBuilder,
    pub(super) trackpads: TrackpadTracker,
    pub(crate) last_input: InputReport,
    /// The last report as the controller sent it, whatever is kept from the PC.
    pub(super) last_report: InputReport,
    pub(super) last_battery: Option<sc26_hid::BatteryReport>,
    pub(super) accel_rate_hz: u16,
    pub(super) gyro_rate_hz: u16,
    pub(super) last_accel_at: Option<Instant>,
    pub(super) last_gyro_at: Option<Instant>,
    pub(super) last_keepalive_at: Instant,
    pub(super) imu_enabled: bool,
    pub(super) prev_local_buttons: u32,
    pub(super) prev_local_axes: [i16; 4],
    pub(super) local_pad_contacts: [Option<LocalPadContact>; 2],
    pub(super) prev_local_pad_clicks: u32,
    /// Buttons held while the reports were not the PC's (Nightjar's or Steam's menu, another
    /// window), trackpad clicks from a local menu and buttons held when leaving the wheel.
    /// Full HID reports repeat them until physically released.
    pub(super) suppressed_buttons: u32,
    /// The left and right trigger as Steam's menu, another window or Nightjar's menu left them.
    pub(super) suppressed_triggers: [TriggerElsewhere; 2],
    pub(crate) chord: Sc26ChordState,
    /// How long the controller has sent no state report (synchronous mode; the worker counts for
    /// its own handles).
    pub(super) silence: StateSilence,
    /// Lizard mode was turned off on this handle and comes back when it closes.
    pub(super) lizard_off: bool,
    /// The handle was set up and its attributes read as it opened, a moment ago.
    pub(super) fresh_probe: bool,
}

/// A report's sticks and triggers, as SDL gives an axis.
fn out(report: &InputReport) -> [i16; 6] {
    [
        report.left_stick.0,
        report.left_stick.1,
        report.right_stick.0,
        report.right_stick.1,
        trigger_u8_to_sdl_i16(report.left_trigger),
        trigger_u8_to_sdl_i16(report.right_trigger),
    ]
}

/// Whether the player did something between two reports. The controller sends them all the time:
/// its motion sensor, the drift of a stick and a hand on a grip are nothing the player did.
fn used(before: &InputReport, now: &InputReport) -> bool {
    use nightjar_policy::screen_rest::axis_in_use;
    let touched = |before: TrackpadState, now: TrackpadState| {
        before.touched != now.touched || now.touched && before != now
    };
    (before.buttons ^ now.buttons) & !sc26_hid::TOUCH_ONLY_FLAGS != 0
        || touched(before.left_pad, now.left_pad)
        || touched(before.right_pad, now.right_pad)
        || out(before)
            .into_iter()
            .zip(out(now))
            .any(|(before, now)| axis_in_use(now) && before != now)
}

impl Sc26Controller {
    /// Whether a button, stick or trigger is held as it is.
    pub(super) fn held(&self) -> bool {
        self.linked
            && (self.last_report.buttons & !sc26_hid::TOUCH_ONLY_FLAGS != 0
                || out(&self.last_report)
                    .into_iter()
                    .any(nightjar_policy::screen_rest::axis_in_use))
    }
}

impl Drop for Sc26Controller {
    fn drop(&mut self) {
        if self.lizard_off
            && let Some(device) = self.device.as_deref_mut()
        {
            restore_lizard_mode(device);
        }
    }
}

/// Counts how long the controller behind a handle has sent no state report, by
/// [`sc26_hid::state_silence_step`]. Its firmware sends them all the time, so a linked controller
/// that stops for [`STATE_SILENCE`](super::STATE_SILENCE) is gone, whatever the system still
/// lists: asleep or out of range over Bluetooth, or off without a word from its puck.
pub(super) struct StateSilence {
    silent_ms: u32,
    polled_at: Instant,
}

impl StateSilence {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            silent_ms: 0,
            polled_at: now,
        }
    }

    /// Takes one pass of reads that ended at `now`. `true` when the linked controller sent no
    /// state report for `timeout` and is to be released as if unplugged.
    pub(super) fn poll(
        &mut self,
        got_state: bool,
        linked: bool,
        now: Instant,
        timeout: Duration,
    ) -> bool {
        if got_state || !linked {
            self.silent_ms = 0;
            self.polled_at = now;
            return false;
        }
        let millis = |d: Duration| u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
        let waited_ms = millis(now.saturating_duration_since(self.polled_at));
        // Whole milliseconds are counted: the rest stays for the next pass.
        self.polled_at += Duration::from_millis(u64::from(waited_ms));
        match sc26_hid::state_silence_step(self.silent_ms, waited_ms, millis(timeout)) {
            Some(silent_ms) => {
                self.silent_ms = silent_ms;
                false
            }
            None => {
                self.silent_ms = 0;
                self.polled_at = now;
                true
            }
        }
    }
}

/// Last position used for menu motion, or the stationary anchor while a click settles.
#[derive(Clone, Copy)]
pub(super) struct LocalPadContact {
    x: f32,
    y: f32,
    dragging: bool,
}

impl LocalPadContact {
    fn motion(
        contact: &mut Option<Self>,
        pad: sc26_hid::TrackpadState,
        down: bool,
        was_down: bool,
    ) -> Option<(f32, f32)> {
        if !pad.touched {
            *contact = None;
            return None;
        }
        let anchor = contact.get_or_insert(Self {
            x: pad.x,
            y: pad.y,
            dragging: false,
        });
        let dx = pad.x - anchor.x;
        let dy = pad.y - anchor.y;
        // A click can shift the thumb's contact center. Measure from a fixed point so slow
        // drags cross the 1% radius too, then pass even the smallest steps until release.
        const CLICK_SLOP: f32 = 0.01;
        let small = dx * dx + dy * dy <= CLICK_SLOP * CLICK_SLOP;
        if down && !anchor.dragging && small {
            return None;
        }
        anchor.x = pad.x;
        anchor.y = pad.y;
        // A large move in the press report happens before button-down.
        anchor.dragging = was_down && down;
        // Rebase on release so its jitter never leaks into the next free swipe.
        if was_down && !down && small {
            return None;
        }
        (dx != 0.0 || dy != 0.0).then_some((dx, dy))
    }
}

/// Decoded SC26 host event captured off-lock during non-blocking HID draining.
pub enum Sc26QueuedEvent {
    Input {
        connect_as: u8,
        index: u8,
        slot: u8,
        decoded: InputReport,
        radial_tap: u32,
        touches: [Option<sc26_hid::TrackpadEvent>; 2],
        send_accel: bool,
        send_gyro: bool,
    },
    Battery {
        index: u8,
        slot: u8,
        state: u8,
        percentage: u8,
    },
}

/// Local menu pointer delta, trackpad click, or forced cancel emitted by physical SC26 trackpads
/// outside live stream input (`send_live == false`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sc26PointerEvent {
    /// Relative normalized trackpad movement (`+dx` right, `+dy` down, each in `[-1.0, 1.0]`).
    Move { dx: f32, dy: f32 },
    /// Trackpad click (`primary == true` for right pad / left click; `false` for left pad / right click).
    Button { primary: bool, down: bool },
    /// Cancels any held local trackpad button (controller removed, unlinked, or paused for USB
    /// arbitration) without synthesizing an on-button click (`nightjar#418`).
    Cancel,
}

/// Window-space mouse action produced by [`Sc26MenuCursor`] for Nightjar's launcher and overlay
/// menus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sc26MenuMouseAction {
    Motion {
        x: f32,
        y: f32,
        xrel: f32,
        yrel: f32,
    },
    Button {
        x: f32,
        y: f32,
        primary: bool,
        down: bool,
    },
    /// Cancels any held menu pointer buttons without synthesizing an on-button click
    /// (`nightjar#418`).
    Cancel,
}

/// Translates relative [`Sc26PointerEvent`] deltas and pad clicks into clamped window-space cursor
/// positions, staying synchronized with physical mouse motion while ignoring self-triggered warps.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sc26MenuCursor {
    pos: Option<(f32, f32)>,
    last_warped: Option<(f32, f32)>,
}

impl Sc26MenuCursor {
    /// Isotropic pixels-per-full-pad-swipe scale relative to the window's shorter dimension so
    /// 1080p, 1440p, 4K TVs, and handhelds share identical physical trackpad travel.
    const PAD_SPAN_FACTOR: f32 = 1.2;
    const MIN_SHORT_SIDE: f32 = 480.0;
    const WARP_ECHO_SLOP: f32 = 1.5;

    /// Synchronizes the tracked cursor to a physical mouse position while ignoring the echo of our
    /// own most recent `SDL_WarpMouseInWindow` call.
    pub fn sync(&mut self, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        if let Some((wx, wy)) = self.last_warped
            && (x - wx).abs() <= Self::WARP_ECHO_SLOP
            && (y - wy).abs() <= Self::WARP_ECHO_SLOP
        {
            self.last_warped = None;
            return;
        }
        self.last_warped = None;
        self.pos = Some((x, y));
    }

    /// Current tracked window-space position, if initialized.
    pub fn position(&self) -> Option<(f32, f32)> {
        self.pos
    }

    /// Applies one [`Sc26PointerEvent`] within `window_size` (`(width, height)` in SDL window
    /// coordinates), seeding from `seed_mouse` (if non-zero and inside the window) or window
    /// center on first use.
    pub fn apply(
        &mut self,
        event: Sc26PointerEvent,
        window_size: (f32, f32),
        seed_mouse: Option<(f32, f32)>,
    ) -> Option<Sc26MenuMouseAction> {
        if event == Sc26PointerEvent::Cancel {
            return Some(Sc26MenuMouseAction::Cancel);
        }
        let (w, h) = window_size;
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return None;
        }
        let max_x = (w - 1.0).max(0.0);
        let max_y = (h - 1.0).max(0.0);
        let was_unseeded = self.pos.is_none();
        let (cx, cy) = match self.pos {
            Some((x, y)) => (x.clamp(0.0, max_x), y.clamp(0.0, max_y)),
            None => match seed_mouse {
                Some((x, y))
                    if x.is_finite()
                        && y.is_finite()
                        && (x > 0.0 || y > 0.0)
                        && x <= w
                        && y <= h =>
                {
                    (x.clamp(0.0, max_x), y.clamp(0.0, max_y))
                }
                _ => (w * 0.5, h * 0.5),
            },
        };
        match event {
            Sc26PointerEvent::Move { dx, dy } => {
                if !dx.is_finite() || !dy.is_finite() {
                    return None;
                }
                let span = w.min(h).max(Self::MIN_SHORT_SIDE) * Self::PAD_SPAN_FACTOR;
                let nx = (cx + dx * span).clamp(0.0, max_x);
                let ny = (cy + dy * span).clamp(0.0, max_y);
                let xrel = nx - cx;
                let yrel = ny - cy;
                self.pos = Some((nx, ny));
                if !was_unseeded && xrel == 0.0 && yrel == 0.0 {
                    return None;
                }
                self.last_warped = Some((nx, ny));
                Some(Sc26MenuMouseAction::Motion {
                    x: nx,
                    y: ny,
                    xrel,
                    yrel,
                })
            }
            Sc26PointerEvent::Button { primary, down } => {
                self.pos = Some((cx, cy));
                Some(Sc26MenuMouseAction::Button {
                    x: cx,
                    y: cy,
                    primary,
                    down,
                })
            }
            Sc26PointerEvent::Cancel => Some(Sc26MenuMouseAction::Cancel),
        }
    }
}

/// Result of draining SC26 HID handles outside the `InputQueue` mutex.
#[derive(Default)]
pub struct Sc26Drained {
    pub(super) wheel: crate::gamepad::WheelCapture,
    pub removed_slots: Vec<u8>,
    pub cancelled_touches: Vec<(u8, sc26_hid::TrackpadEvent)>,
    pub events: Vec<Sc26QueuedEvent>,
    pub local_events: Vec<SDL_Event>,
    pub local_pointer: Vec<Sc26PointerEvent>,
    /// True when a controller began to send state reports during this drain: on an idle wireless
    /// puck, or on a handle that was silent.
    pub linked_any: bool,
}

impl Sc26Drained {
    pub fn is_empty(&self) -> bool {
        self.removed_slots.is_empty() && self.cancelled_touches.is_empty() && self.events.is_empty()
    }

    /// True when flushing to `InputQueue` has work given whether live stream input is active.
    pub fn has_host_work(&self, send_live: bool) -> bool {
        !self.removed_slots.is_empty()
            || !self.cancelled_touches.is_empty()
            || (send_live && !self.events.is_empty())
    }
}

fn wheel_stick(input: &InputReport) -> (f32, f32) {
    let axis = |value: i16| (f32::from(value) / 32767.0).clamp(-1.0, 1.0);
    let stick = |(x, y)| (axis(x), -axis(y));
    let left = stick(input.left_stick);
    let right = stick(input.right_stick);
    let l = left.0.hypot(left.1);
    let r = right.0.hypot(right.1);
    if l.max(r) < nightjar_policy::radial_wheel::STICK_CANCEL_RADIUS {
        (0., 0.)
    } else if l >= r {
        left
    } else {
        right
    }
}

fn motion_due(last: &mut Option<Instant>, rate_hz: u16, now: Instant) -> bool {
    if rate_hz == 0 {
        return false;
    }
    let interval = Duration::from_nanos(1_000_000_000 / u64::from(rate_hz));
    match *last {
        None => {
            *last = Some(now);
            true
        }
        Some(prev) if now.saturating_duration_since(prev) >= interval => {
            *last = if now.saturating_duration_since(prev) < interval.saturating_mul(2) {
                Some(prev + interval)
            } else {
                Some(now)
            };
            true
        }
        Some(_) => false,
    }
}

impl Sc26Controller {
    pub(super) fn is_ble(&self) -> bool {
        sc26_hid::is_sc26_ble(self.info.vid, self.info.pid)
    }

    pub(super) fn is_puck(&self) -> bool {
        sc26_hid::is_sc26_puck(self.info.vid, self.info.pid)
    }

    pub(super) fn pad_identity(&self) -> PadIdentity {
        PadIdentity {
            vid: self.info.vid,
            pid: self.info.pid,
            busid: self.info.busid.clone(),
            seen: self.seen_generation,
        }
    }

    /// The log line for a controller that connected, as [`crate::gamepad`] writes it for SDL's.
    pub(super) fn arrival_line(&self) -> String {
        format!(
            "controller {}: {:?} {:04x}:{:04x}, type steam, read by Nightjar's own driver",
            sc26_joystick_id(self.index).0,
            sc26_hid::product_name(self.info.pid),
            self.info.vid,
            self.info.pid
        )
    }

    pub(crate) fn key(&self) -> String {
        if self.is_ble() {
            format!("ble:{:04x}:{:04x}", self.info.vid, self.info.pid)
        } else {
            format!("usb:{:04x}:{:04x}", self.info.vid, self.info.pid)
        }
    }

    pub(super) fn name(&self) -> String {
        sc26_hid::product_name(self.info.pid).to_owned()
    }

    /// Turns lizard mode off and reads the firmware attributes for a controller whose state
    /// reports just began (synchronous mode). `None` when the handle opened a moment ago and
    /// that was done then.
    pub(super) fn probe_for_link(&mut self) -> Option<AttributesBuilder> {
        if std::mem::take(&mut self.fresh_probe) {
            return None;
        }
        let pid = self.info.pid;
        let attributes = self
            .device
            .as_deref_mut()
            .map(|device| init_and_probe(device, pid));
        self.lizard_off |= attributes.is_some();
        attributes
    }

    pub(super) fn sync_imu(&mut self, want: bool) -> bool {
        if self.imu_enabled == want {
            return false;
        }
        if let Some(device) = self.device.as_deref_mut() {
            let _ = device.send_feature_report(&sc26_hid::build_set_imu_mode_request(want));
        }
        self.imu_enabled = want;
        true
    }

    /// Runs hardware lizard-disable + attribute feature queries outside `InputQueue` locks
    /// when a controller needs a fresh probe (e.g. after reconnect `reset()`).
    pub(super) fn probe_if_needed(&mut self) {
        if !self.linked || !self.needs_probe || self.refused {
            return;
        }
        let Some(device) = self.device.as_deref_mut() else {
            return;
        };
        let fresh = init_and_probe(device, self.info.pid);
        if fresh.build().valid_mask != 0 {
            self.attributes = fresh;
        }
        self.needs_probe = false;
    }

    /// Sends `ControllerIdentity`, `0x5500_0008` (`SteamAttributes`, when announcing as Steam and
    /// probe succeeded), and controller arrival in order with zero HID I/O under the `InputQueue`
    /// mutex.
    pub(super) fn announce(
        &mut self,
        active_mask: Option<u16>,
        motion: bool,
        forced_ctype: u8,
        queue: &mut InputQueue,
    ) {
        if !self.linked || self.refused || usize::from(self.sent_as) >= MAX_PADS {
            return;
        }
        let slot = self.sent_as;
        let (kind, caps, supported_buttons) = self.arrival_spec(forced_ctype, motion);
        let _ = queue.send_controller_identity(slot, self.info.vid, self.info.pid);
        if kind == LI_CTYPE_STEAM {
            let attrs = self.attributes.build_for_slot(slot);
            if attrs.valid_mask != 0 {
                let _ = queue.send_steam_attributes(attrs);
            }
        }
        if let Some(mask) = active_mask {
            let _ = queue.send_controller_arrival(slot, mask, kind, supported_buttons, caps);
        } else {
            let _ = queue.send_controller_capabilities(slot, kind, supported_buttons, caps);
        }
        self.announced = true;
        if let Some(battery) = self.last_battery {
            let _ = queue.send_controller_battery(slot, battery.state, battery.percentage);
        }
    }

    /// Clears local trackpad tracking on controller disconnect, wireless unlink, or removal,
    /// emitting [`Sc26PointerEvent::Cancel`] if a pad click was held so overlays never synthesize
    /// an accidental button activation (`nightjar#418`).
    pub(super) fn release_local_pointer(&mut self, local_pointer: &mut Vec<Sc26PointerEvent>) {
        self.local_pad_contacts = [None; 2];
        self.suppressed_buttons = 0;
        self.suppressed_triggers = Default::default();
        if self.prev_local_pad_clicks != 0 {
            self.prev_local_pad_clicks = 0;
            if local_pointer.last() != Some(&Sc26PointerEvent::Cancel) {
                local_pointer.push(Sc26PointerEvent::Cancel);
            }
        }
    }

    /// Leaves local menu pointer mode for live gameplay: latches any still-held locally initiated
    /// trackpad click bits into `suppressed_buttons` so they never leak into forwarded gameplay
    /// reports until physically released, and clears local trackpad tracking (`nightjar#418`).
    pub(super) fn suspend_local_pointer_for_live(
        &mut self,
        local_pointer: &mut Vec<Sc26PointerEvent>,
    ) {
        self.local_pad_contacts = [None; 2];
        if self.prev_local_pad_clicks == 0 {
            return;
        }
        const LOCAL_PAD_CLICKS: [(u32, bool); 2] =
            [(RIGHT_PAD_CLICK_FLAG, true), (LEFT_PAD_CLICK_FLAG, false)];
        let held = self.prev_local_pad_clicks;
        self.suppressed_buttons |= held & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG);
        self.last_input.buttons &= !self.suppressed_buttons;
        self.prev_local_pad_clicks = 0;
        for (flag, primary) in LOCAL_PAD_CLICKS {
            if held & flag != 0 {
                local_pointer.push(Sc26PointerEvent::Button {
                    primary,
                    down: false,
                });
            }
        }
    }

    /// The PC gets the reports again: a button held now was not pressed for it, and counts as up
    /// until it is let go. Fingers resting on a grip or stick are no press.
    pub(super) fn leave_out_held(&mut self) {
        self.suppressed_buttons |= self.last_input.buttons & !sc26_hid::TOUCH_ONLY_FLAGS;
        self.last_input.buttons &= !self.suppressed_buttons;
    }

    /// The same for the triggers. One that still counts as up stays so.
    pub(super) fn leave_out_held_triggers(&mut self) {
        let input = &mut self.last_input;
        for (elsewhere, value) in self
            .suppressed_triggers
            .iter_mut()
            .zip([&mut input.left_trigger, &mut input.right_trigger])
        {
            if !elsewhere.is_held() {
                *elsewhere = TriggerElsewhere::left_at(*value);
            }
            *value = 0;
        }
    }

    fn leave_out_triggers(&mut self) {
        let input = &mut self.last_input;
        for (elsewhere, value) in self
            .suppressed_triggers
            .iter_mut()
            .zip([&mut input.left_trigger, &mut input.right_trigger])
        {
            if !elsewhere.passes(*value) {
                *value = 0;
            }
        }
    }

    pub(crate) fn finish_wheel(&mut self) {
        self.suppressed_buttons |=
            self.last_input.buttons | super::sdl_button_bit_to_moonlight(self.chord.radial_held);
        self.chord.radial_held = 0;
        self.last_input.buttons = 0;
        self.chord.radial_stick = None;
    }

    pub(super) fn apply_input_report(
        &mut self,
        decoded: InputReport,
        motion: bool,
        emit_local_pointer: bool,
        now: Instant,
        drained: &mut Sc26Drained,
    ) {
        if !self.linked {
            return;
        }
        if used(&std::mem::replace(&mut self.last_report, decoded), &decoded) {
            crate::screen_rest::person_did_something();
        }
        let has_local_id = usize::from(self.index) < MAX_PADS;
        let which = sc26_joystick_id(self.index);
        let sdl_buttons = moonlight_buttons_to_sdl_mask(decoded.buttons);
        let changed = sdl_buttons ^ self.prev_local_buttons;
        let wheel = &mut drained.wheel;
        let held = self.chord.radial_held;
        if changed != 0 {
            self.chord.radial_held &= sdl_buttons;
            if wheel.button != 0 && wheel.owner.is_none_or(|id| id == which.0) {
                // Record taps in HID order, before a later report in the batch can press
                // another button. They bypass local chords but still use the player's mapping.
                if wheel.owner == Some(which.0)
                    && held == wheel.button
                    && self.chord.radial_held == 0
                    && !wheel.local_only
                {
                    self.chord.radial_tap =
                        Some((super::sdl_button_bit_to_moonlight(held), Instant::now()));
                }
                if changed & sdl_buttons & wheel.button != 0 {
                    self.chord.radial_tap = None;
                }
                if changed & sdl_buttons != 0 {
                    // A second button makes a chord in this report.
                    self.chord.radial_held = if sdl_buttons == wheel.button {
                        wheel.button
                    } else {
                        0
                    };
                    if self.chord.radial_held != 0 {
                        self.chord.radial_stick = None;
                    }
                }
                wheel.owner = (self.chord.radial_held != 0).then_some(which.0);
            }
        }
        if held != 0 || self.chord.radial_held != 0 {
            let pressing = held == 0;
            let moved = decoded.left_stick != self.last_input.left_stick
                || decoded.right_stick != self.last_input.right_stick;
            if pressing || moved {
                let stick = wheel_stick(&decoded);
                // Releasing the stick together with the button commits the last sector.
                // Resting stick noise must not undo a choice made with the trackpad.
                if stick != (0., 0.)
                    || (self.chord.radial_held != 0
                        && !pressing
                        && wheel_stick(&self.last_input) != (0., 0.))
                {
                    self.chord.radial_stick = Some(stick);
                }
            }
        }
        if changed != 0 {
            if has_local_id {
                for bit in 0..BUTTON_MAP.len() {
                    if changed & (1u32 << bit) != 0 {
                        let down = sdl_buttons & (1u32 << bit) != 0;
                        // A press sent in a live chord must never arm the wheel later in this
                        // batch. Decide here, before a later report changes the held buttons.
                        if down && wheel.button == 1u32 << bit && self.chord.radial_held == 0 {
                            continue;
                        }
                        drained
                            .local_events
                            .push(synth_button_event(which, bit as u8, down));
                    }
                }
            }
            self.prev_local_buttons = sdl_buttons;
        }
        let axes = [
            decoded.left_stick.0,
            invert(decoded.left_stick.1),
            trigger_u8_to_sdl_i16(decoded.left_trigger),
            trigger_u8_to_sdl_i16(decoded.right_trigger),
        ];
        const LOCAL_AXES: [SDL_GamepadAxis; 4] = [
            SDL_GAMEPAD_AXIS_LEFTX,
            SDL_GAMEPAD_AXIS_LEFTY,
            SDL_GAMEPAD_AXIS_LEFT_TRIGGER,
            SDL_GAMEPAD_AXIS_RIGHT_TRIGGER,
        ];
        for (idx, axis) in LOCAL_AXES.into_iter().enumerate() {
            if axes[idx] != self.prev_local_axes[idx] {
                if has_local_id {
                    drained
                        .local_events
                        .push(synth_axis_event(which, axis, axes[idx]));
                }
                self.prev_local_axes[idx] = axes[idx];
            }
        }
        const PAD_CLICK_MASK: u32 = RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG;
        self.suppressed_buttons &= decoded.buttons;
        if emit_local_pointer && has_local_id {
            let pad_clicks = (decoded.buttons & PAD_CLICK_MASK) & !self.suppressed_buttons;
            let click_changed = pad_clicks ^ self.prev_local_pad_clicks;
            for (contact, (pad, flag)) in self.local_pad_contacts.iter_mut().zip([
                (decoded.left_pad, LEFT_PAD_CLICK_FLAG),
                (decoded.right_pad, RIGHT_PAD_CLICK_FLAG),
            ]) {
                if let Some((dx, dy)) = LocalPadContact::motion(
                    contact,
                    pad,
                    pad_clicks & flag != 0,
                    self.prev_local_pad_clicks & flag != 0,
                ) {
                    if let Some(Sc26PointerEvent::Move {
                        dx: prev_dx,
                        dy: prev_dy,
                    }) = drained.local_pointer.last_mut()
                    {
                        *prev_dx += dx;
                        *prev_dy += dy;
                    } else {
                        drained
                            .local_pointer
                            .push(Sc26PointerEvent::Move { dx, dy });
                    }
                }
            }
            const LOCAL_PAD_CLICKS: [(u32, bool); 2] =
                [(RIGHT_PAD_CLICK_FLAG, true), (LEFT_PAD_CLICK_FLAG, false)];
            if click_changed != 0 {
                for (flag, primary) in LOCAL_PAD_CLICKS {
                    if click_changed & flag != 0 {
                        drained.local_pointer.push(Sc26PointerEvent::Button {
                            primary,
                            down: (pad_clicks & flag) != 0,
                        });
                    }
                }
                self.prev_local_pad_clicks = pad_clicks;
            }
        } else {
            self.suspend_local_pointer_for_live(&mut drained.local_pointer);
            self.suppressed_buttons &= decoded.buttons;
        }
        let mut live_decoded = decoded;
        live_decoded.buttons &= !self.suppressed_buttons;
        if self.chord.radial_held != 0 {
            live_decoded.buttons &= !super::sdl_button_bit_to_moonlight(self.chord.radial_held);
        }
        self.last_input = live_decoded;
        self.leave_out_triggers();
        let live_decoded = self.last_input;
        if !self.refused && self.announced {
            let touches = self
                .trackpads
                .update(live_decoded.left_pad, live_decoded.right_pad);
            let send_accel = motion && motion_due(&mut self.last_accel_at, self.accel_rate_hz, now);
            let send_gyro = motion && motion_due(&mut self.last_gyro_at, self.gyro_rate_hz, now);
            drained.events.push(Sc26QueuedEvent::Input {
                connect_as: self.mapping.connect_as,
                index: self.index,
                slot: self.sent_as,
                decoded: live_decoded,
                radial_tap: self.chord.radial_tap.map_or(0, |(bit, _)| bit),
                touches,
                send_accel,
                send_gyro,
            });
        }
    }

    pub(super) fn apply_battery_report(
        &mut self,
        battery: sc26_hid::BatteryReport,
        out: &mut Vec<Sc26QueuedEvent>,
    ) {
        if !self.linked {
            return;
        }
        let changed = self.last_battery != Some(battery);
        self.last_battery = Some(battery);
        if changed && !self.refused && self.announced {
            out.push(Sc26QueuedEvent::Battery {
                index: self.index,
                slot: self.sent_as,
                state: battery.state,
                percentage: battery.percentage,
            });
        }
    }

    /// A drain can contain the departing pad's last input and its replacement's
    /// arrival. Do not replay old presses or touches after cancelling the old pad.
    pub(super) fn retire_input(&mut self, drained: &mut Sc26Drained) {
        let mut cancel = self.trackpads.cancel_all();
        drained.events.retain(|event| {
            let (index, touches) = match event {
                Sc26QueuedEvent::Battery { index, .. } => return *index != self.index,
                Sc26QueuedEvent::Input { index, touches, .. } => (index, touches),
            };
            if *index != self.index {
                return true;
            }
            // An UP waiting in this batch already cleared the tracker, but has
            // not reached the host yet. Cancel that contact too.
            for touch in touches.iter().flatten() {
                if touch.event == sc26_hid::touch_event::UP {
                    cancel[touch.touchpad as usize] = Some(sc26_hid::TrackpadEvent {
                        event: sc26_hid::touch_event::CANCEL_ALL,
                        ..*touch
                    });
                }
            }
            false
        });
        drained
            .cancelled_touches
            .extend(cancel.into_iter().flatten().map(|ev| (self.sent_as, ev)));
        drained.removed_slots.push(self.sent_as);
    }

    pub(crate) fn take_cancelled_contacts(&mut self) -> Vec<(u8, sc26_hid::TrackpadEvent)> {
        self.trackpads
            .cancel_all()
            .into_iter()
            .flatten()
            .map(|ev| (self.sent_as, ev))
            .collect()
    }

    pub(super) fn cancel_contacts(&mut self, queue: &mut InputQueue) {
        for (slot, ev) in self.take_cancelled_contacts() {
            let _ = queue.send_controller_touch(
                slot,
                ev.event,
                ev.touchpad,
                ev.pointer_id,
                0.0,
                0.0,
                0.0,
            );
        }
    }

    pub(super) fn arrival_spec(&self, forced: u8, motion: bool) -> (u8, u16, u32) {
        Self::arrival_with(&self.mapping, self.settings, forced, motion)
    }

    /// The launch description must use the upcoming stream's remaps, even while another is playing.
    pub(crate) fn arrival_with(
        mapping: &Mapping,
        settings: PadSettings,
        forced: u8,
        motion: bool,
    ) -> (u8, u16, u32) {
        let (kind, caps, buttons) = sc26_arrival_spec(mapping.effective_connect_as(forced), motion);
        let mut supported = InputReport {
            buttons,
            ..Default::default()
        };
        Self::map_with(mapping, settings, &mut supported);
        (kind, caps, supported.buttons)
    }

    /// Local chords operate on physical buttons. Apply the profile only to the outgoing state.
    pub(crate) fn map_input(&self, input: &mut InputReport) {
        Self::map_with(&self.mapping, self.settings, input);
    }

    fn map_with(mapping: &Mapping, settings: PadSettings, input: &mut InputReport) {
        let raw = moonlight_buttons_to_sdl_mask(input.buttons);
        let mapped = mapping.apply(raw, Self::axes(input), settings);
        // Steam reports the final click separately from trigger travel. Move both together.
        let clicks = [LEFT_TRIGGER_CLICK_FLAG, RIGHT_TRIGGER_CLICK_FLAG];
        let mut extra = input.buttons & !BUTTON_MAP.iter().fold(0, |mask, flag| mask | flag);
        extra &= !(LEFT_TRIGGER_CLICK_FLAG | RIGHT_TRIGGER_CLICK_FLAG);
        for (target, source) in clicks.into_iter().zip(&mapping.axes[4..]) {
            if (5..=6).contains(source) && input.buttons & clicks[*source as usize - 5] != 0 {
                extra |= target;
            }
        }
        input.buttons = extra | mapped.buttons;
        input.left_trigger = mapped.lt;
        input.right_trigger = mapped.rt;
        input.left_stick = mapped.ls;
        input.right_stick = mapped.rs;
        input.gyro_dps = mapping.map_gyro(input.gyro_dps);
    }

    fn axes(r: &InputReport) -> [i16; 6] {
        [
            r.left_stick.0,
            invert(r.left_stick.1),
            r.right_stick.0,
            invert(r.right_stick.1),
            trigger_u8_to_sdl_i16(r.left_trigger),
            trigger_u8_to_sdl_i16(r.right_trigger),
        ]
    }

    /// Physical `(buttons, axes)` in SDL3's `1 << SDL_GamepadButton` and Y-down axis convention
    /// so Controller Studio's `Mapping::apply` and `stop_test` read SC26 identically to SDL pads
    /// (`nightjar#417`).
    pub(super) fn preview_raw(&self) -> (u32, [i16; 6]) {
        (
            moonlight_buttons_to_sdl_mask(self.last_input.buttons),
            Self::axes(&self.last_input),
        )
    }
}
