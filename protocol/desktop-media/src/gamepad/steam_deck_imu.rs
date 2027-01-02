//! Direct read-only Steam Deck hidraw reader for SteamOS Game Mode where Steam Virtual Gamepad
//! (`28de:11ff`) hides SDL motion sensors, dual trackpads, and back grips on the underlying
//! controller (`28de:1205`).
//!
//! Input report layout (`SteamDeckStatePacket_t`) and sensor axis orientation follow SDL3's
//! `SDL_hidapi_steamdeck.c` (zlib) and `rust/core/input-policy/src/steam_deck.rs`.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{button, motion_type, touch_event};
use nightjar_core::session::{InputHandle, now_us};
use sdl3_sys::everything::*;

use crate::gamepad_types::{
    BUTTON_MAP, CTYPE_NINTENDO, CTYPE_PS, CTYPE_STEAM, Mapping, drops_motion_and_touchpad_for,
};

use super::Gamepads;
use super::steam_deck_grips::{self as grips, Grips, Physical};

/// How long the sensor has to report only zeros while the PC wants motion before the player is told.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const MOTION_OFF_AFTER_US: u64 = 3_000_000;

pub(super) const VALVE_VENDOR_ID: u16 = 0x28de;
pub(super) const STEAM_DECK_PRODUCT_ID: u16 = 0x1205;
pub(super) const STEAM_VIRTUAL_GAMEPAD_PRODUCT_ID: u16 = 0x11ff;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const ACCEL_SCALE: f32 = 2.0 * 9.80665 / 32768.0;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const GYRO_SCALE: f32 = 2000.0 / 32768.0;

// `SteamDeckStatePacket_t` button bits (`rust/core/input-policy/src/steam_deck.rs`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_L_L5: u32 = 0x0000_8000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_L_R5: u32 = 0x0001_0000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_L_RIGHT_PAD_CLICK: u32 = 0x0004_0000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_L_LEFT_PAD_TOUCH: u32 = 0x0008_0000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_L_RIGHT_PAD_TOUCH: u32 = 0x0010_0000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_H_L4: u32 = 0x0000_0200;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_BTN_H_R4: u32 = 0x0000_0400;
/// The Deck's buttons that Steam's virtual gamepad has too, with their SDL ones, and the trackpad
/// clicks.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_OWN_BUTTONS: [(u32, u32); 17] = [
    (0x0000_0080, 1 << SDL_GAMEPAD_BUTTON_SOUTH.0),
    (0x0000_0020, 1 << SDL_GAMEPAD_BUTTON_EAST.0),
    (0x0000_0040, 1 << SDL_GAMEPAD_BUTTON_WEST.0),
    (0x0000_0010, 1 << SDL_GAMEPAD_BUTTON_NORTH.0),
    (0x0000_1000, 1 << SDL_GAMEPAD_BUTTON_BACK.0),
    (0x0000_2000, 1 << SDL_GAMEPAD_BUTTON_GUIDE.0),
    (0x0000_4000, 1 << SDL_GAMEPAD_BUTTON_START.0),
    (0x0040_0000, 1 << SDL_GAMEPAD_BUTTON_LEFT_STICK.0),
    (0x0400_0000, 1 << SDL_GAMEPAD_BUTTON_RIGHT_STICK.0),
    (0x0000_0008, 1 << SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0),
    (0x0000_0004, 1 << SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0),
    (0x0000_0100, 1 << SDL_GAMEPAD_BUTTON_DPAD_UP.0),
    (0x0000_0800, 1 << SDL_GAMEPAD_BUTTON_DPAD_DOWN.0),
    (0x0000_0400, 1 << SDL_GAMEPAD_BUTTON_DPAD_LEFT.0),
    (0x0000_0200, 1 << SDL_GAMEPAD_BUTTON_DPAD_RIGHT.0),
    (0x0002_0000, grips::LEFT_PAD_CLICK),
    (DECK_BTN_L_RIGHT_PAD_CLICK, grips::RIGHT_PAD_CLICK),
];
/// The travel from which a trigger counts as pulled: a grip pulls Steam's all the way, and the
/// Deck's own counts sooner so that it explains Steam's, also with a hair trigger.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DECK_TRIGGER_PULLED: u16 = 2_000;
const STEAM_TRIGGER_PULLED: i16 = 8_000;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct DeckPadTouch {
    pub touching: bool,
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DeckHidSample {
    pub accel_ms2: [f32; 3],
    pub gyro_dps: [f32; 3],
    pub pads: [DeckPadTouch; 2],
    /// Steam Deck buttons omitted by `Steam Virtual Gamepad` (L4/R4/L5/R5 and right pad click).
    pub extra_buttons: u32,
    /// The Deck's other buttons and triggers as [`Physical`] takes them.
    pub own_buttons: u32,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DeckImuSample {
    pub accel_ms2: [f32; 3],
    pub gyro_dps: [f32; 3],
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pad_x_from_raw(raw: i16) -> f32 {
    (f32::from(raw) / 65536.0 + 0.5).clamp(0.0, 1.0)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pad_y_from_raw(raw: i16) -> f32 {
    (0.5 - f32::from(raw) / 65536.0).clamp(0.0, 1.0)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pad_pressure_from_raw(raw: u16) -> f32 {
    (f32::from(raw) / 32767.0).clamp(0.0, 1.0)
}

/// Decodes a 64-byte `ID_CONTROLLER_DECK_STATE` report (or 65-byte with leading `0x00` report ID)
/// including IMU axes, dual trackpad contacts, and back-grip/pad-click buttons.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn parse_deck_hid_report(report: &[u8]) -> Option<DeckHidSample> {
    let payload = match report.len() {
        64 => report,
        65 if report[0] == 0x00 => &report[1..],
        _ => return None,
    };
    if payload[..4] != [0x01, 0x00, 0x09, 64] {
        return None;
    }
    let word_i16 = |at: usize| i16::from_le_bytes([payload[at], payload[at + 1]]);
    let word_u16 = |at: usize| u16::from_le_bytes([payload[at], payload[at + 1]]);
    let dword_u32 = |at: usize| {
        u32::from_le_bytes([
            payload[at],
            payload[at + 1],
            payload[at + 2],
            payload[at + 3],
        ])
    };
    let buttons_l = dword_u32(8);
    let buttons_h = dword_u32(12);
    let mut extra_buttons = 0u32;
    if buttons_h & DECK_BTN_H_R4 != 0 {
        extra_buttons |= button::PADDLE1;
    }
    if buttons_h & DECK_BTN_H_L4 != 0 {
        extra_buttons |= button::PADDLE2;
    }
    if buttons_l & DECK_BTN_L_R5 != 0 {
        extra_buttons |= button::PADDLE3;
    }
    if buttons_l & DECK_BTN_L_L5 != 0 {
        extra_buttons |= button::PADDLE4;
    }
    if buttons_l & DECK_BTN_L_RIGHT_PAD_CLICK != 0 {
        extra_buttons |= button::TOUCHPAD;
    }
    let mut own_buttons = DECK_OWN_BUTTONS
        .iter()
        .filter(|(deck, _)| buttons_l & deck != 0)
        .fold(0, |all, (_, own)| all | own);
    if word_u16(44) >= DECK_TRIGGER_PULLED {
        own_buttons |= grips::LEFT_TRIGGER;
    }
    if word_u16(46) >= DECK_TRIGGER_PULLED {
        own_buttons |= grips::RIGHT_TRIGGER;
    }
    let pads = [
        DeckPadTouch {
            touching: buttons_l & DECK_BTN_L_LEFT_PAD_TOUCH != 0,
            x: pad_x_from_raw(word_i16(16)),
            y: pad_y_from_raw(word_i16(18)),
            pressure: pad_pressure_from_raw(word_u16(56)),
        },
        DeckPadTouch {
            touching: buttons_l & DECK_BTN_L_RIGHT_PAD_TOUCH != 0,
            x: pad_x_from_raw(word_i16(20)),
            y: pad_y_from_raw(word_i16(22)),
            pressure: pad_pressure_from_raw(word_u16(58)),
        },
    ];
    let (ax, ay, az) = (
        f32::from(word_i16(24)),
        f32::from(word_i16(26)),
        f32::from(word_i16(28)),
    );
    let (gx, gy, gz) = (
        f32::from(word_i16(30)),
        f32::from(word_i16(32)),
        f32::from(word_i16(34)),
    );
    Some(DeckHidSample {
        accel_ms2: [ax * ACCEL_SCALE, az * ACCEL_SCALE, -ay * ACCEL_SCALE],
        gyro_dps: [gx * GYRO_SCALE, gz * GYRO_SCALE, -gy * GYRO_SCALE],
        pads,
        extra_buttons,
        own_buttons,
    })
}

/// Decodes IMU samples from a 64-byte `ID_CONTROLLER_DECK_STATE` report (or 65-byte with leading `0x00`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn parse_deck_state_report(report: &[u8]) -> Option<DeckImuSample> {
    let sample = parse_deck_hid_report(report)?;
    Some(DeckImuSample {
        accel_ms2: sample.accel_ms2,
        gyro_dps: sample.gyro_dps,
    })
}

pub(super) fn is_steam_deck_pad(usb_id: (u16, u16), name: &str) -> bool {
    usb_id == (VALVE_VENDOR_ID, STEAM_VIRTUAL_GAMEPAD_PRODUCT_ID)
        || usb_id == (VALVE_VENDOR_ID, STEAM_DECK_PRODUCT_ID)
        || name.eq_ignore_ascii_case("Steam Virtual Gamepad")
        || name.eq_ignore_ascii_case("Steam Deck Controller")
}

/// Steam Deck built-in controls use an Xbox layout, so `Automatic` (`CTYPE_UNKNOWN`) keeps the
/// Xbox profile instead of advertising IMU sensors that make Rubylight switch to DualSense
/// (#221). Motion engages when explicitly pinned to PlayStation, Nintendo, or Steam Controller.
pub(super) fn wants_steam_deck_motion(connect_as: u8) -> bool {
    matches!(connect_as, CTYPE_PS | CTYPE_NINTENDO | CTYPE_STEAM)
}

/// The back grips `mapping` makes another button of. Steam's gamepad has no grips, so these are read
/// from the Deck under every "Connect as", where the others stay as they were.
pub(super) fn remapped_grips(mapping: &Mapping) -> u32 {
    let grips = button::PADDLE1 | button::PADDLE2 | button::PADDLE3 | button::PADDLE4;
    let buttons = BUTTON_MAP.iter().zip(&mapping.buttons);
    buttons
        .filter(|(own, to)| *own & grips != 0 && to.is_some_and(|to| to != 0 && to != **own))
        .fold(0, |all, (own, _)| all | own)
}

pub(super) fn is_deck_imu_candidate(usb_id: (u16, u16), name: &str, has_sdl_sensors: bool) -> bool {
    !has_sdl_sensors && is_steam_deck_pad(usb_id, name)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn uevent_matches_steam_deck(uevent: &str) -> bool {
    uevent.lines().any(|line| {
        let Some((key, value)) = line.trim().split_once('=') else { return false };
        if !key.eq_ignore_ascii_case("HID_ID") {
            return false;
        }
        let mut p = value.split(':');
        matches!(
            (p.next(), p.next(), p.next(), p.next()),
            (Some(bus), Some(vid), Some(pid), None)
                if !bus.is_empty() && vid.eq_ignore_ascii_case("000028DE") && pid.eq_ignore_ascii_case("00001205")
        )
    })
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn is_controller_interface(interface_num: &str) -> bool {
    u8::from_str_radix(interface_num.trim(), 16) == Ok(2)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Default)]
pub(super) struct RateGate {
    last_slot_us: Option<u64>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl RateGate {
    pub(super) fn should_emit(&mut self, now_us: u64, rate_hz: u16) -> bool {
        if rate_hz == 0 {
            self.last_slot_us = None;
            return false;
        }
        let interval_us = 1_000_000 / u64::from(rate_hz.clamp(1, 1000));
        match self.last_slot_us {
            Some(last) => {
                let elapsed = now_us.saturating_sub(last);
                if elapsed < interval_us {
                    return false;
                }
                // Advance by one interval to preserve cadence phase (e.g. 250 Hz hardware at a
                // 200 Hz host request emits 4/5 packets = 200 Hz instead of halving to 125 Hz),
                // snapping to `now_us` after an idle gap so buffered reads never burst.
                self.last_slot_us = Some(if elapsed >= interval_us * 2 {
                    now_us
                } else {
                    last.saturating_add(interval_us)
                });
                true
            }
            None => {
                self.last_slot_us = Some(now_us);
                true
            }
        }
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DeckTouchEvent {
    pub event: u8,
    pub touchpad: u8,
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

/// Tracks per-trackpad touch contact transitions for raw Steam Deck hidraw reports.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Default)]
pub(super) struct DeckTouchTracker {
    active: [Option<(f32, f32, f32)>; 2],
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl DeckTouchTracker {
    pub(super) fn update(
        &mut self,
        pads: [DeckPadTouch; 2],
        allowed: bool,
    ) -> [Option<DeckTouchEvent>; 2] {
        if !allowed {
            return self.cancel_all();
        }
        let mut out = [None, None];
        for (i, pad) in pads.into_iter().enumerate() {
            let touchpad = i as u8;
            if pad.touching {
                let cur = (pad.x, pad.y, pad.pressure);
                match self.active[i] {
                    None => {
                        self.active[i] = Some(cur);
                        out[i] = Some(DeckTouchEvent {
                            event: touch_event::DOWN,
                            touchpad,
                            x: cur.0,
                            y: cur.1,
                            pressure: cur.2,
                        });
                    }
                    Some(prev) if prev != cur => {
                        self.active[i] = Some(cur);
                        out[i] = Some(DeckTouchEvent {
                            event: touch_event::MOVE,
                            touchpad,
                            x: cur.0,
                            y: cur.1,
                            pressure: cur.2,
                        });
                    }
                    Some(_) => {}
                }
            } else if self.active[i].take().is_some() {
                out[i] = Some(DeckTouchEvent {
                    event: touch_event::UP,
                    touchpad,
                    x: 0.0,
                    y: 0.0,
                    pressure: 0.0,
                });
            }
        }
        out
    }

    pub(super) fn cancel_all(&mut self) -> [Option<DeckTouchEvent>; 2] {
        let mut out = [None, None];
        for (i, slot) in self.active.iter_mut().enumerate() {
            if slot.take().is_some() {
                out[i] = Some(DeckTouchEvent {
                    event: touch_event::CANCEL,
                    touchpad: i as u8,
                    x: 0.0,
                    y: 0.0,
                    pressure: 0.0,
                });
            }
        }
        out
    }

    pub(super) fn active_mask(&self) -> u8 {
        (u8::from(self.active[0].is_some())) | (u8::from(self.active[1].is_some()) << 1)
    }
}

#[derive(Default)]
pub(super) struct DeckImuShared {
    stop: AtomicBool,
    sending: AtomicBool,
    refused: AtomicBool,
    /// True when activated on demand by an explicit host `SetMotionEventState` request
    /// (e.g. virtual Steam Deck attached over `usbip-win2`), allowing `Automatic` (`CTYPE_UNKNOWN`)
    /// to emit raw motion, trackpads, and back grips while keeping Xbox fallback on arrival.
    host_requested: AtomicBool,
    touchpad_as_mouse: AtomicBool,
    sent_as: AtomicU8,
    forced_ctype: AtomicU8,
    accel_rate_hz: AtomicU16,
    gyro_rate_hz: AtomicU16,
    /// Bitmask of Steam Deck buttons currently pressed in raw hidraw (PADDLE1..4 | TOUCHPAD).
    extra_buttons: AtomicU32,
    /// The Deck's own buttons, which tell a button Steam presses for a grip from a real one.
    physical: Mutex<Physical>,
    /// When a grip that waits for Steam's answer is due (µs), 0 for none: the reader wakes the
    /// main loop then, which sleeps longer while the picture stands still.
    grips_due_us: AtomicU64,
    /// Discrete `extra_buttons` transitions, each with its time, queued by the hidraw reader so
    /// brief press+release taps never coalesce to `0` before the main loop flushes `send_state`.
    extra_transitions: Mutex<VecDeque<(u64, u32)>>,
    /// Set by the hidraw reader when `extra_buttons` changes so the main loop flushes `send_state`.
    buttons_dirty: AtomicBool,
    /// Bitmask (bit 0 = left pad, bit 1 = right pad) of active hidraw touch contacts.
    active_touches: AtomicU8,
    /// Bumped by `DeckImu::cancel_touches` so `run_reader` resets its local `DeckTouchTracker`.
    touch_cancel_gen: AtomicU64,
    /// When the wanted motion data turned to nothing but zeros (µs + 1), 0 while it has values.
    motion_zero_since_us: AtomicU64,
    /// The sensor is switched off: see [`DeckImuShared::watch_sensor`].
    motion_off: AtomicBool,
    /// Main-loop wake callback invoked on `extra_buttons` transitions so idle frames wake at once.
    waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    mapping: Mutex<Mapping>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
type ReadyMotion = (u8, Option<[f32; 3]>, Option<[f32; 3]>);

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ReadyHid {
    pub sent_as: u8,
    pub accel: Option<[f32; 3]>,
    pub gyro: Option<[f32; 3]>,
    pub touches: [Option<DeckTouchEvent>; 2],
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn send_motion(queue: &mut InputQueue, (sent_as, accel, gyro): ReadyMotion) {
    if let Some([ax, ay, az]) = accel {
        let _ = queue.send_controller_motion(sent_as, motion_type::ACCEL, ax, ay, az);
    }
    if let Some([gx, gy, gz]) = gyro {
        let _ = queue.send_controller_motion(sent_as, motion_type::GYRO, gx, gy, gz);
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn send_hid(queue: &mut InputQueue, ready: ReadyHid) {
    send_motion(queue, (ready.sent_as, ready.accel, ready.gyro));
    for ev in ready.touches.into_iter().flatten() {
        let _ = queue.send_controller_touch(
            ready.sent_as,
            ev.event,
            ev.touchpad,
            0,
            ev.x,
            ev.y,
            ev.pressure,
        );
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl DeckImuShared {
    fn effective_connect_as(&self, mapping: &Mapping) -> u8 {
        mapping.effective_connect_as(self.forced_ctype.load(Ordering::Acquire))
    }

    fn allows_input(&self, mapping: &Mapping) -> bool {
        let connect_as = self.effective_connect_as(mapping);
        if drops_motion_and_touchpad_for(connect_as) {
            return false;
        }
        self.host_requested.load(Ordering::Acquire) || wants_steam_deck_motion(connect_as)
    }

    fn allows_touchpads(&self, mapping: &Mapping) -> bool {
        let connect_as = self.effective_connect_as(mapping);
        self.allows_input(mapping)
            && !self.touchpad_as_mouse.load(Ordering::Acquire)
            && connect_as != CTYPE_NINTENDO
    }

    /// Notices a sensor that Steam Input switched off (nightjar#351): the reports go on with every
    /// axis at exactly zero, which a running accelerometer never shows because of gravity.
    fn watch_sensor(&self, sample: &DeckHidSample, now_us: u64) {
        let wanted = self.accel_rate_hz.load(Ordering::Acquire) != 0
            || self.gyro_rate_hz.load(Ordering::Acquire) != 0;
        let zero = sample
            .accel_ms2
            .iter()
            .chain(&sample.gyro_dps)
            .all(|axis| *axis == 0.0);
        if !wanted || !zero {
            self.motion_zero_since_us.store(0, Ordering::Release);
            return;
        }
        match self.motion_zero_since_us.load(Ordering::Acquire) {
            0 => self
                .motion_zero_since_us
                .store(now_us.saturating_add(1), Ordering::Release),
            since if now_us.saturating_sub(since - 1) >= MOTION_OFF_AFTER_US => {
                self.motion_off.store(true, Ordering::Release);
            }
            _ => {}
        }
    }

    fn update_extra_buttons(&self, buttons: u32) {
        let prev = self.extra_buttons.swap(buttons, Ordering::AcqRel);
        if prev != buttons {
            crate::screen_rest::person_did_something();
            {
                let mut queue = self
                    .extra_transitions
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if queue.back().map(|&(_, last)| last) != Some(buttons) {
                    if queue.len() >= 64 {
                        queue.pop_front();
                    }
                    queue.push_back((now_us(), buttons));
                }
            }
            self.buttons_dirty.store(true, Ordering::Release);
            self.wake();
        }
    }

    fn wake(&self) {
        let wake = self.waker.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn wake_for_grips(&self, now_us: u64) {
        let due = self.grips_due_us.load(Ordering::Acquire);
        if due != 0
            && now_us >= due
            && self
                .grips_due_us
                .compare_exchange(due, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            self.wake();
        }
    }

    /// Resets `touches` when `DeckImu::cancel_touches` bumped `touch_cancel_gen` on the main thread.
    pub(super) fn sync_touch_cancel(
        &self,
        last_gen: &mut u64,
        touches: &mut DeckTouchTracker,
    ) -> bool {
        let current_gen = self.touch_cancel_gen.load(Ordering::Acquire);
        if current_gen != *last_gen {
            *last_gen = current_gen;
            *touches = DeckTouchTracker::default();
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn prepare_motion(
        &self,
        report: &[u8],
        now_us: u64,
        accel_gate: &mut RateGate,
        gyro_gate: &mut RateGate,
    ) -> Option<ReadyMotion> {
        let sample = parse_deck_state_report(report)?;
        if !self.sending.load(Ordering::Acquire) || self.refused.load(Ordering::Acquire) {
            return None;
        }
        let mapping = self.mapping.lock().unwrap_or_else(|p| p.into_inner());
        if !self.allows_input(&mapping) {
            return None;
        }
        let accel = accel_gate
            .should_emit(now_us, self.accel_rate_hz.load(Ordering::Acquire))
            .then_some(sample.accel_ms2);
        let gyro = gyro_gate
            .should_emit(now_us, self.gyro_rate_hz.load(Ordering::Acquire))
            .then(|| mapping.map_gyro(sample.gyro_dps));
        drop(mapping);
        (accel.is_some() || gyro.is_some())
            .then(|| (self.sent_as.load(Ordering::Acquire), accel, gyro))
    }

    /// Returns whether `hid` touch events may be forwarded under `expected_cancel_gen`, sending
    /// only motion if `DeckImu::cancel_touches` bumped `touch_cancel_gen` in the meantime.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn send_hid_if_current(
        &self,
        queue: &mut InputQueue,
        expected_cancel_gen: u64,
        mut hid: ReadyHid,
        active_mask: u8,
    ) -> bool {
        if !self.sending.load(Ordering::Acquire) {
            // Paused since this report was read: the zero that ended the turn is already queued.
            (hid.accel, hid.gyro) = (None, None);
        }
        if self.touch_cancel_gen.load(Ordering::Acquire) != expected_cancel_gen {
            send_motion(queue, (hid.sent_as, hid.accel, hid.gyro));
            return false;
        }
        self.active_touches.store(active_mask, Ordering::Release);
        send_hid(queue, hid);
        true
    }

    /// Processes a raw Steam Deck hidraw packet: updates extra buttons, tracks trackpad touch
    /// transitions, and rate-gates accel/gyro samples.
    fn prepare_hid(
        &self,
        report: &[u8],
        now_us: u64,
        accel_gate: &mut RateGate,
        gyro_gate: &mut RateGate,
        touches: &mut DeckTouchTracker,
    ) -> Option<ReadyHid> {
        let sample = parse_deck_hid_report(report)?;
        self.physical
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .update(sample.own_buttons, sample.extra_buttons, now_us);
        self.wake_for_grips(now_us);
        let active = self.sending.load(Ordering::Acquire) && !self.refused.load(Ordering::Acquire);
        let (allowed, touch_allowed, mapped_gyro, grips) = {
            let mapping = self.mapping.lock().unwrap_or_else(|p| p.into_inner());
            let allowed = active && self.allows_input(&mapping);
            let touch_allowed = active && self.allows_touchpads(&mapping);
            let accel_wanted = allowed
                && accel_gate.should_emit(now_us, self.accel_rate_hz.load(Ordering::Acquire));
            let gyro = (allowed
                && gyro_gate.should_emit(now_us, self.gyro_rate_hz.load(Ordering::Acquire)))
            .then(|| mapping.map_gyro(sample.gyro_dps));
            let grips = if active && !allowed {
                remapped_grips(&mapping)
            } else {
                0
            };
            (allowed, touch_allowed, (accel_wanted, gyro), grips)
        };
        let extra = if allowed {
            if touch_allowed {
                sample.extra_buttons
            } else {
                sample.extra_buttons & !button::TOUCHPAD
            }
        } else {
            sample.extra_buttons & grips
        };
        if allowed {
            self.watch_sensor(&sample, now_us);
        } else {
            self.motion_zero_since_us.store(0, Ordering::Release);
        }
        self.update_extra_buttons(extra);
        let touch_events = touches.update(sample.pads, touch_allowed);
        let (accel, gyro) = if allowed {
            (mapped_gyro.0.then_some(sample.accel_ms2), mapped_gyro.1)
        } else {
            (None, None)
        };
        let has_touch = touch_events.iter().any(Option::is_some);
        if has_touch {
            crate::screen_rest::person_did_something();
        }
        (accel.is_some() || gyro.is_some() || has_touch).then(|| ReadyHid {
            sent_as: self.sent_as.load(Ordering::Acquire),
            accel,
            gyro,
            touches: touch_events,
        })
    }

    fn cancel_when_paused(&self, touches: &mut DeckTouchTracker) -> Option<ReadyHid> {
        if self.sending.load(Ordering::Acquire) && !self.refused.load(Ordering::Acquire) {
            return None;
        }
        self.update_extra_buttons(0);
        let cancelled = touches.cancel_all();
        self.active_touches.store(0, Ordering::Release);
        cancelled.iter().any(Option::is_some).then(|| ReadyHid {
            sent_as: self.sent_as.load(Ordering::Acquire),
            accel: None,
            gyro: None,
            touches: cancelled,
        })
    }
}

/// The time of an SDL event on [`now_us`]'s clock.
fn event_us(event_ns: u64) -> u64 {
    // SAFETY: a plain clock read.
    let age_ns = unsafe { SDL_GetTicksNS() }.saturating_sub(event_ns);
    now_us().saturating_sub(age_ns / 1_000)
}

pub(super) struct DeckImu {
    device_path: Option<PathBuf>,
    retry_at: Option<Instant>,
    shared: Arc<DeckImuShared>,
    worker: Option<JoinHandle<()>>,
    /// Which grips Steam already presses a button for, on the thread that has the controllers.
    grips: RefCell<Grips>,
    /// The right trackpad's click as the PC knows it.
    touchpad_sent: Cell<u32>,
}

impl DeckImu {
    pub(super) fn new(device_path: PathBuf) -> Self {
        Self {
            device_path: Some(device_path),
            retry_at: None,
            shared: Arc::new(DeckImuShared::default()),
            worker: None,
            grips: RefCell::default(),
            touchpad_sent: Cell::new(0),
        }
    }

    pub(super) fn new_host_requested(device_path: PathBuf) -> Self {
        let imu = Self::new(device_path);
        imu.shared.host_requested.store(true, Ordering::Release);
        imu
    }

    pub(super) fn is_host_requested(&self) -> bool {
        self.shared.host_requested.load(Ordering::Acquire)
    }

    pub(super) fn set_host_requested(&self, requested: bool) {
        self.shared
            .host_requested
            .store(requested, Ordering::Release);
    }

    pub(super) fn sync(
        &self,
        sent_as: u8,
        refused: bool,
        mapping: &Mapping,
        touchpad_as_mouse: bool,
        forced_ctype: u8,
    ) {
        self.shared.sent_as.store(sent_as, Ordering::Release);
        self.shared.refused.store(refused, Ordering::Release);
        self.shared
            .forced_ctype
            .store(forced_ctype, Ordering::Release);
        self.shared
            .touchpad_as_mouse
            .store(touchpad_as_mouse, Ordering::Release);
        let mut guard = self
            .shared
            .mapping
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if *guard != *mapping {
            *guard = mapping.clone();
        }
    }

    pub(super) fn set_sending(&self, sending: bool) {
        self.shared.sending.store(sending, Ordering::Release);
        if !sending {
            let mut grips = self.grips.borrow_mut();
            self.shared.update_extra_buttons(0);
            self.drain_extra_transitions();
            self.shared.grips_due_us.store(0, Ordering::Release);
            grips.pause(now_us());
            self.touchpad_sent.set(0);
        }
    }

    /// The Deck's buttons that go to the PC on top of Steam's gamepad.
    pub(super) fn extra_buttons(&self) -> u32 {
        self.grips.borrow().sent() | self.touchpad_sent.get()
    }

    /// Input goes to the PC again: `buttons` and `axes` are what Steam's virtual gamepad holds, as
    /// SDL reports it. The events in between went elsewhere.
    fn resume(&self, buttons: u32, axes: [i16; 6]) {
        let mut held = buttons & ((2 << SDL_GAMEPAD_BUTTON_DPAD_RIGHT.0) - 1);
        for (axis, trigger) in [
            (SDL_GAMEPAD_AXIS_LEFT_TRIGGER, grips::LEFT_TRIGGER),
            (SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, grips::RIGHT_TRIGGER),
        ] {
            if axes[axis.0 as usize] >= STEAM_TRIGGER_PULLED {
                held |= trigger;
            }
        }
        self.grips.borrow_mut().resume(held, now_us());
    }

    /// A button of Steam's virtual gamepad, with the time of its SDL event.
    pub(super) fn steam_button(&self, button: u8, down: bool, event_ns: u64) {
        if i32::from(button) <= SDL_GAMEPAD_BUTTON_DPAD_RIGHT.0 {
            let mut grips = self.grips.borrow_mut();
            grips.steam(1 << button, down, event_us(event_ns));
        }
    }

    /// An axis of Steam's virtual gamepad: only its triggers count.
    pub(super) fn steam_trigger(&self, axis: u8, value: i16, event_ns: u64) {
        let trigger = match SDL_GamepadAxis(i32::from(axis)) {
            SDL_GAMEPAD_AXIS_LEFT_TRIGGER => grips::LEFT_TRIGGER,
            SDL_GAMEPAD_AXIS_RIGHT_TRIGGER => grips::RIGHT_TRIGGER,
            _ => return,
        };
        let pulled = value >= STEAM_TRIGGER_PULLED;
        let mut grips = self.grips.borrow_mut();
        grips.steam(trigger, pulled, event_us(event_ns));
    }

    #[cfg(test)]
    pub(super) fn push_test_extra_at(&self, buttons: u32, at_us: u64) {
        let prev = self.shared.extra_buttons.swap(buttons, Ordering::AcqRel);
        if prev != buttons {
            let mut queue = self
                .shared
                .extra_transitions
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if queue.back().map(|&(_, last)| last) != Some(buttons) {
                queue.push_back((at_us, buttons));
            }
            self.shared.buttons_dirty.store(true, Ordering::Release);
        }
    }

    /// Takes in what the reader saw since the last call and decides which grips go out. Returns
    /// each change of [`Self::extra_buttons`] in order.
    pub(super) fn step_extra(&self, now_us: u64) -> Vec<u32> {
        let transitions = self.drain_extra_transitions();
        let mut grips = self.grips.borrow_mut();
        let mut out = Vec::new();
        if transitions.is_empty() && !grips.pending() {
            return out;
        }
        let mut physical = self
            .shared
            .physical
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut touchpad = self.touchpad_sent.get();
        let mut last = grips.sent() | touchpad;
        let mut note = |state: u32| {
            if state != last {
                last = state;
                out.push(state);
            }
        };
        for (at, buttons) in transitions {
            grips.deck(buttons, &physical, at);
            touchpad = if grips.pressed_here(&physical, grips::RIGHT_PAD_CLICK) {
                buttons & button::TOUCHPAD
            } else {
                0
            };
            note(grips.sent() | touchpad);
        }
        grips.settle(&mut physical, now_us);
        note(grips.sent() | touchpad);
        self.touchpad_sent.set(touchpad);
        self.shared
            .grips_due_us
            .store(grips.due_at().unwrap_or(0), Ordering::Release);
        out
    }

    fn drain_extra_transitions(&self) -> Vec<(u64, u32)> {
        if !self.shared.buttons_dirty.swap(false, Ordering::AcqRel) {
            return Vec::new();
        }
        let mut queue = self
            .shared
            .extra_transitions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        queue.drain(..).collect()
    }

    pub(super) fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        *self.shared.waker.lock().unwrap_or_else(|p| p.into_inner()) = Some(waker);
    }

    /// The grips that go to the PC with `mapping`: all of them, or only the remapped ones where
    /// nothing else is read from the Deck.
    pub(super) fn grips(&self, mapping: &Mapping) -> u32 {
        Self::grip_buttons(self.all_grips(mapping), mapping)
    }

    pub(super) fn all_grips(&self, mapping: &Mapping) -> bool {
        self.shared.allows_input(mapping)
    }

    pub(super) fn grip_buttons(all: bool, mapping: &Mapping) -> u32 {
        if all {
            button::PADDLE1 | button::PADDLE2 | button::PADDLE3 | button::PADDLE4
        } else {
            remapped_grips(mapping)
        }
    }

    /// Whether the hidraw reader should stay active (for trackpads, back grips, or IMU).
    pub(super) fn wants_reader(&self) -> bool {
        let mapping = self
            .shared
            .mapping
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        self.grips(&mapping) != 0
    }

    /// Synchronously cancels any active hidraw trackpad touches on `queue` (e.g. when the stream
    /// menu opens or controller state is released) and signals `run_reader` to reset its local
    /// `DeckTouchTracker`.
    pub(super) fn cancel_touches(&self, queue: &mut InputQueue) {
        let mask = self.shared.active_touches.swap(0, Ordering::AcqRel);
        self.shared.touch_cancel_gen.fetch_add(1, Ordering::AcqRel);
        if mask == 0 || self.shared.refused.load(Ordering::Acquire) {
            return;
        }
        let sent_as = self.shared.sent_as.load(Ordering::Acquire);
        for touchpad in 0u8..2 {
            if mask & (1 << touchpad) != 0 {
                let _ = queue.send_controller_touch(
                    sent_as,
                    touch_event::CANCEL,
                    touchpad,
                    0,
                    0.0,
                    0.0,
                    0.0,
                );
            }
        }
    }

    /// Starts the `nightjar-deck-imu` hidraw reader if not already running (independent of
    /// accel/gyro rates so dual trackpads and back grips work even at 0 Hz or with motion off).
    pub(super) fn ensure_started(&mut self, input: &InputHandle) {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return;
        }
        let now = Instant::now();
        if !self.reader_due(now) {
            return;
        }
        self.shared.stop.store(false, Ordering::Release);
        let (path, shared, input) = (self.device_path.clone(), self.shared.clone(), input.clone());
        match std::thread::Builder::new()
            .name("nightjar-deck-imu".into())
            .spawn(move || {
                if let Some(path) = path.or_else(find_steam_deck_hidraw)
                    && !shared.stop.load(Ordering::Acquire)
                {
                    run_reader(path, shared, input);
                }
            }) {
            Ok(handle) => self.worker = Some(handle),
            Err(error) => {
                self.retry_at = Some(now + DECK_IMU_PROBE_BACKOFF);
                eprintln!("nightjar: Steam Deck IMU thread failed: {error}");
            }
        }
    }

    fn reader_due(&mut self, now: Instant) -> bool {
        if let Some(worker) = self.worker.take() {
            // Only unexpected exits reach here. The old hidraw number can now belong to another device.
            let _ = worker.join();
            self.device_path = None;
            self.retry_at = Some(now + DECK_IMU_PROBE_BACKOFF);
        }
        self.retry_at.is_none_or(|at| now >= at)
    }

    pub(super) fn set_rate(&mut self, kind: u8, rate_hz: u16, input: Option<&InputHandle>) {
        match kind {
            motion_type::ACCEL => self.shared.accel_rate_hz.store(rate_hz, Ordering::Release),
            motion_type::GYRO => self.shared.gyro_rate_hz.store(rate_hz, Ordering::Release),
            _ => return,
        }
        let rates_zero = self.shared.accel_rate_hz.load(Ordering::Acquire) == 0
            && self.shared.gyro_rate_hz.load(Ordering::Acquire) == 0;
        if rates_zero && !self.wants_reader() {
            self.stop();
            return;
        }
        if (!rates_zero || self.wants_reader())
            && let Some(input) = input
        {
            self.ensure_started(input);
        }
    }

    pub(super) fn stop(&mut self) {
        self.retry_at = None;
        self.shared.accel_rate_hz.store(0, Ordering::Release);
        self.shared.gyro_rate_hz.store(0, Ordering::Release);
        self.shared.motion_zero_since_us.store(0, Ordering::Release);
        self.shared.motion_off.store(false, Ordering::Release);
        self.shared.sending.store(false, Ordering::Release);
        self.grips.replace(Grips::default());
        self.touchpad_sent.set(0);
        self.shared.grips_due_us.store(0, Ordering::Release);
        self.shared.extra_buttons.store(0, Ordering::Release);
        self.shared
            .extra_transitions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.shared.buttons_dirty.store(false, Ordering::Release);
        self.shared.active_touches.store(0, Ordering::Release);
        self.shared.touch_cancel_gen.fetch_add(1, Ordering::AcqRel);
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for DeckImu {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Minimum cooldown between failed Steam Deck `hidraw` IMU probes when neither the attached pad
/// set nor the candidate pad's `connect_as` mapping changed.
pub(super) const DECK_IMU_PROBE_BACKOFF: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct DeckImuProbeBackoff {
    last_failed_at: Option<Instant>,
    last_pad_ids: Vec<SDL_JoystickID>,
    last_candidate: Option<(SDL_JoystickID, u8)>,
}

impl DeckImuProbeBackoff {
    pub(super) fn reset(&mut self) {
        self.last_failed_at = None;
        self.last_pad_ids.clear();
        self.last_candidate = None;
    }

    pub(super) fn should_probe(
        &self,
        now: Instant,
        pad_ids: &[SDL_JoystickID],
        candidate: (SDL_JoystickID, u8),
    ) -> bool {
        let Some(failed_at) = self.last_failed_at else {
            return true;
        };
        if self.last_candidate != Some(candidate) || self.last_pad_ids.as_slice() != pad_ids {
            return true;
        }
        now.saturating_duration_since(failed_at) >= DECK_IMU_PROBE_BACKOFF
    }

    pub(super) fn note_failed(
        &mut self,
        now: Instant,
        pad_ids: Vec<SDL_JoystickID>,
        candidate: (SDL_JoystickID, u8),
    ) {
        self.last_failed_at = Some(now);
        self.last_pad_ids = pad_ids;
        self.last_candidate = Some(candidate);
    }
}

/// Only the probe runs off-thread. The main loop still owns the pad and both requested rates.
pub(super) struct DeckSearch {
    candidate: (SDL_JoystickID, u8),
    rates: [u16; 2],
    worker: JoinHandle<Option<PathBuf>>,
}

impl DeckSearch {
    /// Keeps the PC's newest rate for the pad this search is for.
    pub(super) fn update_rate(&mut self, pad: SDL_JoystickID, slot: usize, rate: u16) {
        if self.candidate.0 == pad {
            self.rates[slot] = rate;
        }
    }
}

/// Takes the accelerometer's and the gyroscope's rates the PC asked for during a search.
fn start_motion(imu: &mut DeckImu, sent: &[Cell<u16>; 2], rates: [u16; 2]) {
    let kinds = [motion_type::ACCEL, motion_type::GYRO];
    for ((kind, sent), rate) in kinds.into_iter().zip(sent).zip(rates) {
        imu.set_rate(kind, rate, None);
        sent.set(rate);
    }
}

impl Gamepads {
    pub(super) fn refresh_deck_imu(&mut self) {
        // A hotplug or a mapping change can make the reader available again.
        for pad in &mut self.pads {
            if let Some(imu) = &mut pad.deck_imu {
                imu.retry_at = None;
            }
        }
        self.refresh_deck_imu_with(Instant::now(), find_steam_deck_hidraw);
    }

    pub(super) fn refresh_deck_imu_with(
        &mut self,
        now: Instant,
        probe: impl FnOnce() -> Option<PathBuf>,
    ) {
        let native = self
            .pads
            .iter()
            .any(|p| p.usb_id == (VALVE_VENDOR_ID, STEAM_DECK_PRODUCT_ID) && p.has_sdl_sensors());
        if native {
            self.deck_imu_probe.reset();
            for pad in &mut self.pads {
                if pad.deck_imu.take().is_some() {
                    pad.motion_rates[0].set(0);
                    pad.motion_rates[1].set(0);
                    pad.announced = false;
                }
            }
            return;
        }
        let forced_ctype = self.forced_ctype;
        for pad in &mut self.pads {
            let effective = pad.mapping.effective_connect_as(forced_ctype);
            let keep = pad.deck_imu.as_ref().is_some_and(|imu| {
                remapped_grips(&pad.mapping) != 0
                    || !drops_motion_and_touchpad_for(effective)
                        && (wants_steam_deck_motion(effective) || imu.is_host_requested())
            });
            if !keep && pad.deck_imu.take().is_some() {
                pad.motion_rates[0].set(0);
                pad.motion_rates[1].set(0);
                pad.announced = false;
            }
        }
        if !self.pads.iter().any(|p| p.deck_imu.is_some()) {
            let candidate_idx = self.pads.iter().position(|p| {
                (wants_steam_deck_motion(p.mapping.effective_connect_as(forced_ctype))
                    || remapped_grips(&p.mapping) != 0)
                    && is_deck_imu_candidate(p.usb_id, &p.name, p.has_sdl_sensors())
            });
            if let Some(idx) = candidate_idx {
                let pad_ids: Vec<SDL_JoystickID> = self.pads.iter().map(|p| p.id).collect();
                let candidate = (
                    self.pads[idx].id,
                    self.pads[idx].mapping.effective_connect_as(forced_ctype),
                );
                if self.deck_imu_probe.should_probe(now, &pad_ids, candidate) {
                    if let Some(path) = probe() {
                        self.deck_imu_probe.reset();
                        eprintln!(
                            "nightjar: controller {} ({}): reading Steam Deck HID directly from {}",
                            self.pads[idx].sent_as,
                            self.pads[idx].name,
                            path.display()
                        );
                        let imu = DeckImu::new(path);
                        imu.set_sending(self.deck_imu_sending);
                        self.pads[idx].deck_imu = Some(imu);
                        self.pads[idx].announced = false;
                    } else {
                        self.deck_imu_probe.note_failed(now, pad_ids, candidate);
                    }
                }
            } else {
                self.deck_imu_probe.reset();
            }
        }
        let touchpad_as_mouse = self.touchpad_as_mouse;
        for pad in &self.pads {
            if let Some(imu) = &pad.deck_imu {
                imu.sync(
                    pad.sent_as,
                    pad.refused,
                    &pad.mapping,
                    touchpad_as_mouse,
                    forced_ctype,
                );
            }
        }
    }

    pub(super) fn request_deck_motion(&mut self, idx: usize, slot: usize, rate: u16) -> bool {
        self.request_deck_motion_with(idx, slot, rate, find_steam_deck_hidraw)
    }

    fn request_deck_motion_with(
        &mut self,
        idx: usize,
        slot: usize,
        rate: u16,
        probe: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    ) -> bool {
        let pad = &self.pads[idx];
        let effective = pad.mapping.effective_connect_as(self.forced_ctype);
        let candidate = (pad.id, effective);
        if let Some(search) = &mut self.deck_search {
            if search.candidate != candidate {
                return false;
            }
            search.rates[slot] = rate;
            return true;
        }
        if rate == 0
            || pad.refused
            || drops_motion_and_touchpad_for(effective)
            || !is_deck_imu_candidate(pad.usb_id, &pad.name, pad.has_sdl_sensors())
            || self.pads.iter().any(|p| {
                p.deck_imu.is_some()
                    || (p.usb_id == (VALVE_VENDOR_ID, STEAM_DECK_PRODUCT_ID) && p.has_sdl_sensors())
            })
        {
            return false;
        }
        let pad_ids = self.pads.iter().map(|p| p.id).collect::<Vec<_>>();
        let now = Instant::now();
        if !self.deck_imu_probe.should_probe(now, &pad_ids, candidate) {
            return false;
        }
        let Ok(worker) = std::thread::Builder::new()
            .name("nightjar-deck-search".into())
            .spawn(probe)
        else {
            self.deck_imu_probe.note_failed(now, pad_ids, candidate);
            return false;
        };
        let mut rates = [0; 2];
        rates[slot] = rate;
        self.deck_search = Some(DeckSearch {
            candidate,
            rates,
            worker,
        });
        true
    }

    fn finish_deck_search(&mut self) {
        if !self
            .deck_search
            .as_ref()
            .is_some_and(|s| s.worker.is_finished())
        {
            return;
        }
        let DeckSearch {
            candidate,
            rates,
            worker,
        } = self.deck_search.take().unwrap();
        let forced_ctype = self.forced_ctype;
        let Some(pad_idx) = self.pads.iter().position(|p| {
            (p.id, p.mapping.effective_connect_as(forced_ctype)) == candidate
                && !p.refused
                && !p.has_sdl_sensors()
        }) else {
            return;
        };
        // A remapped grip had the Deck read meanwhile: that reader sends the motion too.
        let pad = &mut self.pads[pad_idx];
        if let Some(imu) = &mut pad.deck_imu {
            if rates != [0; 2] {
                imu.set_host_requested(true);
                start_motion(imu, &pad.motion_rates, rates);
            }
            return;
        }
        if rates == [0; 2]
            || self.pads.iter().any(|p| {
                p.deck_imu.is_some()
                    || (p.usb_id == (VALVE_VENDOR_ID, STEAM_DECK_PRODUCT_ID) && p.has_sdl_sensors())
            })
        {
            return;
        }
        let Some(path) = worker.join().ok().flatten() else {
            self.deck_imu_probe.note_failed(
                Instant::now(),
                self.pads.iter().map(|p| p.id).collect(),
                candidate,
            );
            return;
        };
        self.deck_imu_probe.reset();
        let touchpad_as_mouse = self.touchpad_as_mouse;
        let sending = self.deck_imu_sending;
        let pad = &mut self.pads[pad_idx];
        eprintln!(
            "nightjar: controller {} ({}): host requested motion; reading Steam Deck HID directly from {}",
            pad.sent_as,
            pad.name,
            path.display()
        );
        let mut imu = DeckImu::new_host_requested(path);
        imu.sync(
            pad.sent_as,
            pad.refused,
            &pad.mapping,
            touchpad_as_mouse,
            forced_ctype,
        );
        imu.set_sending(sending);
        start_motion(&mut imu, &pad.motion_rates, rates);
        pad.deck_imu = Some(imu);
    }

    /// Whether the PC asked for motion and the Steam Deck's sensor turned out to be switched off
    /// since the last call.
    pub fn take_deck_motion_off(&self) -> bool {
        self.pads
            .iter()
            .filter_map(|pad| pad.deck_imu.as_ref())
            .any(|imu| imu.shared.motion_off.swap(false, Ordering::AcqRel))
    }

    pub(crate) fn set_deck_imu_sending(&mut self, sending: bool) {
        self.deck_imu_sending = sending;
        for pad in &self.pads {
            if let Some(imu) = &pad.deck_imu {
                if sending && !imu.shared.sending.load(Ordering::Acquire) {
                    let (buttons, axes) = pad.raw_physical();
                    imu.resume(buttons, axes);
                }
                imu.set_sending(sending);
            }
        }
    }

    /// Ensures direct Steam Deck hidraw readers are running for every announced pad that wants
    /// trackpad/grip/IMU forwarding, independently of `self.motion` or host IMU rates.
    pub(crate) fn ensure_deck_imu_started(
        &mut self,
        input: &InputHandle,
        waker: &Arc<dyn Fn() + Send + Sync>,
    ) {
        self.finish_deck_search();
        for pad in &mut self.pads {
            if !pad.refused
                && pad.announced
                && let Some(imu) = &mut pad.deck_imu
                && imu.wants_reader()
            {
                imu.set_waker(waker.clone());
                imu.ensure_started(input);
            }
        }
    }

    /// Sends merged controller state for each discrete back-grip or right-trackpad-click
    /// transition reported by a direct Steam Deck hidraw reader since the last frame.
    /// When user button combinations are configured, routes these physical grips through the same
    /// `combo_gate` as SDL buttons so Steam Deck Game Mode grips trigger combinations without leaking.
    /// Lock-free when unchanged.
    pub(crate) fn flush_deck_extra_buttons(&mut self, input: &InputHandle) {
        if !self.deck_imu_sending {
            return;
        }
        let updates = self.collect_deck_extra_updates();
        if updates.is_empty() {
            return;
        }
        input.input(|q| self.apply_deck_extra_updates(updates, q));
    }

    #[cfg(test)]
    pub(super) fn flush_deck_extra_buttons_at(&mut self, q: &mut InputQueue, now: u64) {
        let updates = self.collect_deck_extra_updates_at(now);
        if !updates.is_empty() {
            self.apply_deck_extra_updates(updates, q);
        }
    }

    fn collect_deck_extra_updates(&self) -> Vec<(usize, Vec<u32>)> {
        self.collect_deck_extra_updates_at(now_us())
    }

    fn collect_deck_extra_updates_at(&self, now: u64) -> Vec<(usize, Vec<u32>)> {
        let mut updates: Vec<(usize, Vec<u32>)> = Vec::new();
        for (idx, pad) in self.pads.iter().enumerate() {
            if !pad.refused
                && pad.announced
                && let Some(imu) = &pad.deck_imu
            {
                let transitions = imu.step_extra(now);
                if !transitions.is_empty() {
                    updates.push((idx, transitions));
                }
            }
        }
        updates
    }

    fn apply_deck_extra_updates(&mut self, updates: Vec<(usize, Vec<u32>)>, q: &mut InputQueue) {
        let mask = self.active_mask();
        let pad_settings = self.pad_settings();
        let forced_ctype = self.forced_ctype;
        let has_combos = !self.button_combos.is_empty();
        let here = !self.shortcuts_paused;
        let now_inst = std::time::Instant::now();
        for (idx, transitions) in updates {
            for extra in transitions {
                if !has_combos && self.pads[idx].combo_gate.is_none() {
                    let pad = &self.pads[idx];
                    super::protocol::send_state_with_extra(
                        pad,
                        self.peers(pad.id, q.controller_identity()),
                        extra,
                        mask,
                        q,
                    );
                    continue;
                }
                let extra_sdl =
                    nightjar_policy::controller::pad_combo::moonlight_mask_to_sdl(extra);
                let prev_all = self.pads[idx].raw_all_buttons();
                nightjar_policy::controller::pad_combo::SdlGate::watch(
                    &mut self.pads[idx].combo_gate,
                    has_combos,
                    prev_all,
                );
                self.pads[idx].deck_extra_sdl = extra_sdl;
                let all_sdl = self.pads[idx].raw_all_buttons();
                if let Some((before_sdl, before_inj)) =
                    self.pads[idx].step_combos(all_sdl, &self.button_combos, here, now_inst)
                {
                    self.pads[idx].update_from_injected(
                        before_sdl,
                        before_inj,
                        pad_settings,
                        forced_ctype,
                    );
                    let pad = &self.pads[idx];
                    super::protocol::send_state(
                        pad,
                        self.peers(pad.id, q.controller_identity()),
                        mask,
                        q,
                    );
                }
                self.pads[idx].update_with(pad_settings, forced_ctype);
                let pad = &self.pads[idx];
                super::protocol::send_state(
                    pad,
                    self.peers(pad.id, q.controller_identity()),
                    mask,
                    q,
                );
            }
        }
    }

    pub fn apply_pad_mapping(&mut self, key: &str, mapping: &Mapping) {
        self.mappings.insert(key.to_owned(), mapping.clone());
        for pad in self.pads.iter_mut().filter(|pad| pad.key == key) {
            pad.mapping = self.layers.resolve(key, Some(mapping));
        }
        self.refresh_sc26_mappings();
        self.deck_imu_probe.reset();
        self.refresh_deck_imu();
    }
}

#[cfg(not(target_os = "linux"))]
fn find_steam_deck_hidraw() -> Option<PathBuf> {
    None
}

#[cfg(not(target_os = "linux"))]
fn run_reader(_device_path: PathBuf, _shared: Arc<DeckImuShared>, _input: InputHandle) {}

#[cfg(target_os = "linux")]
#[repr(C)]
struct HidrawDevinfo {
    #[allow(dead_code, reason = "C ABI layout for HIDIOCGRAWINFO ioctl")]
    bustype: u32,
    vendor: i16,
    product: i16,
}

#[cfg(target_os = "linux")]
struct RawFd(libc::c_int);

#[cfg(target_os = "linux")]
impl Drop for RawFd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an open file descriptor owned by `RawFd`.
        unsafe { libc::close(self.0) };
    }
}

#[cfg(target_os = "linux")]
fn open_readonly(path: &std::path::Path) -> Option<RawFd> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC;
    loop {
        // SAFETY: `c_path` is NUL-terminated and opened strictly read-only non-blocking.
        let fd = unsafe { libc::open(c_path.as_ptr(), flags) };
        if fd >= 0 {
            return Some(RawFd(fd));
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return None;
        }
    }
}

#[cfg(target_os = "linux")]
fn poll_and_drain(
    fd: &RawFd,
    timeout_ms: libc::c_int,
    buf: &mut [u8; 128],
    mut on_packet: impl FnMut(&[u8]) -> bool,
) -> Option<bool> {
    let mut pfd = libc::pollfd {
        fd: fd.0,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` points to one valid `pollfd` for `fd.0`.
    let prc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if prc < 0 {
        return (std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR))
            .then_some(false);
    }
    if prc == 0 {
        return Some(false);
    }
    if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
        && pfd.revents & libc::POLLIN == 0
    {
        return None;
    }
    loop {
        // SAFETY: `fd.0` is open and `buf` is valid for `buf.len()` bytes.
        let n = unsafe { libc::read(fd.0, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            if on_packet(&buf[..n as usize]) {
                return Some(true);
            }
            continue;
        }
        if n == 0 {
            return None;
        }
        match std::io::Error::last_os_error().raw_os_error().unwrap_or(0) {
            libc::EINTR => continue,
            libc::EAGAIN => return Some(false),
            _ => return None,
        }
    }
}

#[cfg(target_os = "linux")]
fn sorted_hidraw_names(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with("hidraw"))
        .collect();
    names.sort_by(|a, b| {
        let num = |s: &str| s.strip_prefix("hidraw").and_then(|n| n.parse::<u32>().ok());
        (num(a).unwrap_or(u32::MAX), a).cmp(&(num(b).unwrap_or(u32::MAX), b))
    });
    names
}

#[cfg(target_os = "linux")]
fn find_steam_deck_hidraw() -> Option<PathBuf> {
    const HIDIOCGRAWINFO: libc::Ioctl = 0x8008_4803_u32 as libc::Ioctl;
    let (mut saw_iface, mut missing_iface) = (false, false);
    for name in sorted_hidraw_names(std::path::Path::new("/sys/class/hidraw")) {
        let sys_dev = PathBuf::from("/sys/class/hidraw")
            .join(&name)
            .join("device");
        let Ok(uevent) = std::fs::read_to_string(sys_dev.join("uevent")) else {
            continue;
        };
        if !uevent_matches_steam_deck(&uevent) {
            continue;
        }
        let Ok(iface) = std::fs::read_to_string(sys_dev.join("..").join("bInterfaceNumber")) else {
            missing_iface = true;
            continue;
        };
        saw_iface = true;
        if is_controller_interface(&iface) {
            let dev_path = PathBuf::from("/dev").join(&name);
            if open_readonly(&dev_path).is_some() {
                return Some(dev_path);
            }
        }
    }
    if saw_iface && !missing_iface {
        return None;
    }
    for name in sorted_hidraw_names(std::path::Path::new("/dev")) {
        let dev_path = PathBuf::from("/dev").join(&name);
        let Some(fd) = open_readonly(&dev_path) else {
            continue;
        };
        let mut info = HidrawDevinfo {
            bustype: 0,
            vendor: 0,
            product: 0,
        };
        // SAFETY: `fd.0` is an open hidraw fd and `info` matches `struct hidraw_devinfo`.
        let rc = unsafe { libc::ioctl(fd.0, HIDIOCGRAWINFO, &mut info) };
        if rc < 0
            || (info.vendor as u16, info.product as u16) != (VALVE_VENDOR_ID, STEAM_DECK_PRODUCT_ID)
        {
            continue;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(30);
        let mut buf = [0u8; 128];
        while let Some(rem) = deadline.checked_duration_since(std::time::Instant::now()) {
            let ms = rem.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
            match poll_and_drain(&fd, ms, &mut buf, |p| parse_deck_state_report(p).is_some()) {
                Some(true) => return Some(dev_path),
                Some(false) => continue,
                None => break,
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn run_reader(device_path: PathBuf, shared: Arc<DeckImuShared>, input: InputHandle) {
    let Some(fd) = open_readonly(&device_path) else {
        eprintln!(
            "nightjar: Steam Deck HID: could not open {}",
            device_path.display()
        );
        return;
    };
    let (mut accel_gate, mut gyro_gate) = (RateGate::default(), RateGate::default());
    let mut touches = DeckTouchTracker::default();
    let mut last_cancel_gen = shared.touch_cancel_gen.load(Ordering::Acquire);
    let mut buf = [0u8; 128];
    while !shared.stop.load(Ordering::Acquire) {
        let cont = poll_and_drain(&fd, 50, &mut buf, |pkt| {
            if shared.stop.load(Ordering::Acquire) {
                return true;
            }
            shared.sync_touch_cancel(&mut last_cancel_gen, &mut touches);
            let gen_before = last_cancel_gen;
            if let Some(hid) =
                shared.prepare_hid(pkt, now_us(), &mut accel_gate, &mut gyro_gate, &mut touches)
            {
                let active_mask = touches.active_mask();
                let mut sent_touches = true;
                input.input(|q| {
                    sent_touches = shared.send_hid_if_current(q, gen_before, hid, active_mask);
                });
                if !sent_touches {
                    shared.sync_touch_cancel(&mut last_cancel_gen, &mut touches);
                }
            }
            false
        });
        shared.sync_touch_cancel(&mut last_cancel_gen, &mut touches);
        if let Some(cancelled) = shared.cancel_when_paused(&mut touches) {
            input.input(|q| send_hid(q, cancelled));
        }
        if !matches!(cont, Some(false)) {
            break;
        }
    }
    if let Some(cancelled) = {
        let out = touches.cancel_all();
        shared.active_touches.store(0, Ordering::Release);
        (!shared.refused.load(Ordering::Acquire) && out.iter().any(Option::is_some)).then(|| {
            ReadyHid {
                sent_as: shared.sent_as.load(Ordering::Acquire),
                accel: None,
                gyro: None,
                touches: out,
            }
        })
    } {
        input.input(|q| send_hid(q, cancelled));
    }
}

#[cfg(test)]
mod tests;
