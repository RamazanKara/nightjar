//! Captured mouse motion goes to the PC from the thread that reads the mouse, as each report
//! arrives; keys, clicks and controllers do while the main loop waits in the present.
//!
//! The main loop takes SDL's events once per pass, and with V-Sync a pass waits in the present
//! for most of a refresh: on the 120 Hz laptop panel a 1000 Hz mouse reached the PC as one move
//! per refresh, 5 to 12 ms apart in turn, so a steady swipe moved the PC's pointer in uneven
//! steps. An SDL event filter runs on the thread that pushes the event (SDL's raw input thread
//! for a captured mouse), so motion leaves at the mouse's own pace. A click or wheel turn still
//! waiting for the main loop holds later motion back, so motion never overtakes it.
//!
//! Keys, clicks, wheel turns and controllers waited in the same way, up to a refresh (16.7 ms at
//! 60 Hz), and a stick's moves reached the PC bunched once per refresh. While the loop waits in
//! the present it changes nothing, so for that time it lends the filter what it decides with
//! (whether keys and clicks are the PC's, the settings that map them, its controllers) and a
//! thread reads the controllers, every millisecond while they are in use, as SDL does while the
//! loop waits for events.
//! A key from the system keys hook's thread (it takes the keyboard while "Send system keys"
//! grabs it, system_keys.rs), a click from SDL's raw input thread and a controller event from
//! that thread then leave at once; the loop still gets the keys and
//! clicks, marked, and keeps its state without sending them again. Anything the loop sends or
//! decides on itself (a stream shortcut, an event from before the present, a new controller, a
//! controller chord's action) holds the keys, clicks and controller events after it back, so
//! none overtakes it. In desktop pointer mode the pointer's positions leave the same way, each
//! before the click that follows it. On Linux SDL reads keys, clicks and moves on the main thread;
//! there a thread of its own takes them while the loop waits ([`input_thread`]). Windows gives keys
//! the hook does not take and the desktop pointer to the main thread as well, which reads them in
//! its own waits around the present ([`waits`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

use nightjar_core::input::packets::mouse_button;
use nightjar_core::input::queue::{FAST_MOUSE_FLOOR, InputQueue};
use nightjar_core::session::InputHandle;
use nightjar_policy::controller::pad_shortcut::Combo;
use nightjar_policy::stick_pointer::StickPointer;
use sdl3_sys::everything::*;

#[cfg(any(target_os = "linux", test))]
mod input_thread;
#[cfg(target_os = "macos")]
mod raw_mouse;
mod waits;

use super::input::{KeyInput, key_input, mouse_button_code, send_wheel};
use super::mouse_mode::PointerMap;
use crate::gamepad::{Action, Gamepads};
pub(super) use waits::delay_ns;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) use waits::reads_input;

/// Marks a click or wheel event that motion waits behind until the main loop has sent it.
const ORDERED: u32 = 0x4E4A_4D4F;
/// Marks a key event the main loop handles itself: keys, clicks and controller events after it
/// wait for it too (motion does not).
const QUEUED: u32 = 0x4E4A_5155;
/// Marks a controller/joystick event queued for the main loop; tracked separately from [`QUEUED`]
/// so flushing SDL gamepad events during Windows USB forwarding clears only discarded pad events.
const QUEUED_PAD: u32 = 0x4E4A_5150;
/// Marks a window focus/visibility barrier (focus lost, minimized, hidden): holds both motion
/// (`ordered`) and keys/clicks/controllers (`queued`) until the main loop processes it.
const BARRIER: u32 = 0x4E4A_4252;
/// SDL motion already waiting at a camera-mode switch. It predates both
/// raw activation and any pointer warp made by that switch.
pub(super) const PRESERVED_MOTION: u32 = 0x4E4A_4243;
/// The same ordering guarantee for motion originally recorded in relative
/// mode. Another release in this batch needs to apply its deltas again.
pub(super) const REBASED_MOTION: u32 = 0x4E4A_524D;

pub(super) fn preserved_motion(m: &SDL_MouseMotionEvent) -> bool {
    matches!(m.reserved, PRESERVED_MOTION | REBASED_MOTION)
}

/// Marks a key, click, wheel turn or pointer position the filter sent: the main loop keeps its
/// state, sends nothing.
const SENT: u32 = 0x4E4A_534E;
/// iOS uses the low 16 bits for the number of moves at the moment the
/// filter sent the button. The loop can receive both edges after a drag.
#[cfg(any(target_os = "ios", test))]
const SENT_CLICK: u32 = 0x4E4B_0000;
/// Marks a controller event the filter applied that asks the main loop to act, plus the action's
/// place in [`ACTIONS`]; it holds later events back like [`QUEUED`].
const ACTED: u32 = 0x4E4A_4100;
/// Positions kept for automatic mouse mode between two passes of the main loop: more than any mouse
/// moves in one present.
const SENT_POSITIONS: usize = 256;
const ACTIONS: [Action; 4 + Combo::ALL.len()] = [
    Action::Quit,
    Action::Menu,
    Action::Mouse(false),
    Action::Mouse(true),
    Action::Shortcut(Combo::X),
    Action::Shortcut(Combo::B),
    Action::Shortcut(Combo::A),
    Action::Shortcut(Combo::Up),
    Action::Shortcut(Combo::Down),
    Action::Shortcut(Combo::Left),
    Action::Shortcut(Combo::Right),
];
/// How often controllers are read while the main loop waits in the present: 1 ms (1000 Hz) while
/// the controller is actively producing input or held, relaxing to 4 ms (250 Hz) once idle for a second.
const POLL_ACTIVE_NS: u64 = 1_000_000;
const POLL_IDLE_NS: u64 = 4_000_000;
const POLL_ACTIVE_HOLD_US: u64 = 1_000_000;
/// Minimum analog stick/trigger change treated as intentional controller activity (~3%).
pub const PAD_AXIS_ACTIVITY_THRESHOLD: i32 = 1024;
/// A gyro sample whose largest axis exceeds this (rad/s, ~1.15 deg/s) is activity. A slow aiming
/// turn of 2 deg/s (0.035 rad/s) puts at least 0.035/sqrt(3) = 0.0202 on one axis however the pad
/// is held. A resting pad should stay below: noise of a few mrad/s, and SDL subtracts the pad's
/// calibrated bias (estimated, not measured on a pad).
pub const GYRO_ACTIVITY_THRESHOLD: f32 = 0.02;
const AXIS_JITTER_THRESHOLD: i32 = PAD_AXIS_ACTIVITY_THRESHOLD;

/// Returns whether a peak gyro sample (rad/s) exceeds [`GYRO_ACTIVITY_THRESHOLD`].
pub fn is_gyro_peak_active(gyro_peak: Option<f32>) -> bool {
    gyro_peak.is_some_and(|peak| peak.is_finite() && peak > GYRO_ACTIVITY_THRESHOLD)
}

/// Returns whether `event` is a gyroscope update above [`GYRO_ACTIVITY_THRESHOLD`]; non-gyro
/// sensors (such as accelerometers) and non-finite samples return `false`.
pub fn is_gyro_sensor_event(event: &SDL_Event) -> bool {
    // SAFETY: `gsensor` is read only when `event.r#type == SDL_EVENT_GAMEPAD_SENSOR_UPDATE.0`.
    unsafe {
        if SDL_EventType(event.r#type) != SDL_EVENT_GAMEPAD_SENSOR_UPDATE
            || SDL_SensorType(event.gsensor.sensor) != SDL_SENSOR_GYRO
            || !event.gsensor.data.iter().all(|v| v.is_finite())
        {
            return false;
        }
        let peak = event
            .gsensor
            .data
            .into_iter()
            .map(f32::abs)
            .fold(0.0_f32, f32::max);
        is_gyro_peak_active(Some(peak))
    }
}

/// Stateful per-controller activity filter rejecting resting stick drift and sub-threshold sensor noise.
#[derive(Default)]
pub struct PadActivity {
    /// Inline cache for up to 8 simultaneous pads across standard SDL axes `0..8`
    /// (zero heap allocations and zero hashing on the 1000 Hz gamepad axis path).
    pads: [(u32, [i16; 8]); 8],
    seen: [u8; 8],
    pad_count: u8,
    entries: u16,
    /// Overflow storage for exotic `axis >= 8` or more than 8 simultaneous pads.
    overflow: HashMap<(u32, u8), i16>,
}

impl PadActivity {
    fn clear_all(&mut self) {
        self.pad_count = 0;
        self.entries = 0;
        self.overflow.clear();
    }

    fn update_inline_axis(&mut self, slot: usize, pad: u32, axis: u8, value: i16) -> bool {
        let axis_idx = usize::from(axis);
        let prev = self.pads[slot].1[axis_idx];
        if (i32::from(value) - i32::from(prev)).abs() < AXIS_JITTER_THRESHOLD {
            return false;
        }
        let bit = 1u8 << axis;
        if self.seen[slot] & bit == 0 {
            if self.entries >= 256 {
                self.clear_all();
                self.pads[0] = (pad, [0; 8]);
                self.pads[0].1[axis_idx] = value;
                self.seen[0] = bit;
                self.pad_count = 1;
                self.entries = 1;
                return true;
            }
            self.seen[slot] |= bit;
            self.entries += 1;
        }
        self.pads[slot].1[axis_idx] = value;
        true
    }

    fn note_axis(&mut self, pad: u32, axis: u8, value: i16) -> bool {
        if axis < 8 {
            let count = usize::from(self.pad_count);
            for i in 0..count {
                if self.pads[i].0 == pad {
                    return self.update_inline_axis(i, pad, axis, value);
                }
            }
            if count < self.pads.len() {
                if !self.overflow.is_empty() {
                    let mut axes = [0i16; 8];
                    let mut seen = 0u8;
                    for a in 0u8..8 {
                        if let Some(v) = self.overflow.remove(&(pad, a)) {
                            axes[usize::from(a)] = v;
                            seen |= 1u8 << a;
                        }
                    }
                    if seen != 0 {
                        self.pads[count] = (pad, axes);
                        self.seen[count] = seen;
                        self.pad_count += 1;
                        return self.update_inline_axis(count, pad, axis, value);
                    }
                }
                if i32::from(value).abs() < AXIS_JITTER_THRESHOLD {
                    return false;
                }
                if self.entries >= 256 {
                    self.clear_all();
                }
                let idx = usize::from(self.pad_count);
                let axis_idx = usize::from(axis);
                self.pads[idx] = (pad, [0; 8]);
                self.pads[idx].1[axis_idx] = value;
                self.seen[idx] = 1u8 << axis;
                self.pad_count += 1;
                self.entries += 1;
                return true;
            }
        }
        let prev = self.overflow.get(&(pad, axis)).copied().unwrap_or(0);
        if (i32::from(value) - i32::from(prev)).abs() < AXIS_JITTER_THRESHOLD {
            return false;
        }
        if let Some(slot) = self.overflow.get_mut(&(pad, axis)) {
            *slot = value;
            return true;
        }
        if self.entries >= 256 {
            self.clear_all();
            if axis < 8 {
                let axis_idx = usize::from(axis);
                self.pads[0] = (pad, [0; 8]);
                self.pads[0].1[axis_idx] = value;
                self.seen[0] = 1u8 << axis;
                self.pad_count = 1;
                self.entries = 1;
                return true;
            }
        }
        self.overflow.insert((pad, axis), value);
        self.entries += 1;
        true
    }

    /// Drops cached axis baselines when controller `pad` is removed.
    pub fn remove_pad(&mut self, pad: u32) {
        let count = usize::from(self.pad_count);
        for i in 0..count {
            if self.pads[i].0 == pad {
                self.entries = self
                    .entries
                    .saturating_sub(self.seen[i].count_ones() as u16);
                let last = count - 1;
                self.pads[i] = self.pads[last];
                self.seen[i] = self.seen[last];
                self.pad_count -= 1;
                break;
            }
        }
        if !self.overflow.is_empty() {
            let before = self.overflow.len();
            self.overflow.retain(|&(id, _), _| id != pad);
            self.entries = self
                .entries
                .saturating_sub((before - self.overflow.len()) as u16);
        }
    }

    /// Returns whether `event` represents intentional controller activity (buttons, touchpads,
    /// above-threshold stick/trigger motion, or above-noise-floor gyroscope motion).
    pub fn is_active(&mut self, event: &SDL_Event) -> bool {
        // SAFETY: union members read by event type.
        unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
                | SDL_EVENT_GAMEPAD_BUTTON_UP
                | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
                | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
                | SDL_EVENT_GAMEPAD_TOUCHPAD_UP => true,
                SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                    self.note_axis(event.gaxis.which.0, event.gaxis.axis, event.gaxis.value)
                }
                SDL_EVENT_GAMEPAD_SENSOR_UPDATE => is_gyro_sensor_event(event),
                _ => false,
            }
        }
    }
}

/// Sleep duration (ns) for the controller poller thread between `SDL_UpdateJoysticks` calls.
fn poller_sleep_ns(now_us: u64, last_pad_us: u64) -> u64 {
    if last_pad_us > 0 && now_us.saturating_sub(last_pad_us) < POLL_ACTIVE_HOLD_US {
        POLL_ACTIVE_NS
    } else {
        POLL_IDLE_NS
    }
}

/// Minimum sleep (ns) when clamping the controller poller for an imminent controller-mouse tick,
/// preventing busy-spins while preserving 250 Hz tick phase during blocking presents.
const MOUSE_TICK_SLEEP_FLOOR_NS: u64 = 250_000;

/// Sleep duration (ns) for the controller poller thread, clamped to the next due 250 Hz
/// controller-mouse tick when lent controller mouse emulation is active.
fn poller_sleep_ns_with_mouse(
    now_us: u64,
    last_pad_us: u64,
    mouse_next: Option<std::time::Duration>,
) -> u64 {
    let base = poller_sleep_ns(now_us, last_pad_us);
    match mouse_next {
        Some(next) => {
            let clamped = next.as_nanos().min(u64::MAX as u128) as u64;
            base.min(clamped.max(MOUSE_TICK_SLEEP_FLOOR_NS))
        }
        None => base,
    }
}

/// The mouse speed setting as a factor.
pub fn speed_factor(mouse_speed: u32) -> f32 {
    mouse_speed.clamp(25, 400) as f32 / 100.0
}

/// Inline SSE2-friendly truncation toward zero avoiding `truncf` PLT/GOT calls on baseline x86-64.
/// Every finite `f32` with `|v| >= 2^23` is already an exact integer, and NaN/Inf pass through.
#[inline(always)]
fn trunc_f32(v: f32) -> f32 {
    if v.abs() < 8_388_608.0 {
        // SAFETY: `v.abs() < 2^23` excludes NaN, Inf, and any out-of-range value for `i32`.
        (unsafe { v.to_int_unchecked::<i32>() }) as f32
    } else {
        v
    }
}

/// Scales a relative move and carries the fraction over to the next one; None when nothing
/// whole is left to send. Non-finite inputs or scaled deltas are rejected without poisoning
/// `remainder`.
pub fn scale(remainder: &mut (f32, f32), xrel: f32, yrel: f32, speed: f32) -> Option<(i16, i16)> {
    if !remainder.0.is_finite() {
        remainder.0 = 0.0;
    }
    if !remainder.1.is_finite() {
        remainder.1 = 0.0;
    }
    let (dx, dy) = (xrel * speed + remainder.0, yrel * speed + remainder.1);
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let (ix, iy) = (trunc_f32(dx), trunc_f32(dy));
    *remainder = (dx - ix, dy - iy);
    (ix != 0.0 || iy != 0.0).then_some((ix as i16, iy as i16))
}

/// What the main loop would do with keys, clicks and controllers, unchanging while it waits in
/// the present.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rules {
    /// Captured and focused with the menu hidden: keys are the PC's.
    pub keys: Option<KeyRules>,
    /// The same with nothing of ours under the pointer: clicks and wheel turns are the PC's.
    pub clicks: Option<ClickRules>,
    /// Controllers send: menu hidden, controllers on, focused or allowed in the background.
    pub pads: bool,
    /// Window owns input focus: local controller chords and Start-hold mouse toggle may act.
    pub pads_local_actions: bool,
    /// A controller's stick may move this device's pointer (`Streaming::stick_may_point`).
    pub stick_points: bool,
    /// Keep a camera drag's edges and the motion behind each on the main loop.
    pub right_drag: bool,
}

/// The settings that map a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRules {
    pub system_keys: bool,
    pub right_alt_as_meta: bool,
    pub swap_macos_modifiers: bool,
    pub command_as_ctrl: bool,
}

/// What maps a click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickRules {
    pub nav_buttons: bool,
    /// A Mac's wheel stays vertical while Shift is held (the setting of that name).
    pub shift_wheel_vertical: bool,
    /// Scroll speed, in percent.
    pub scroll_speed: u32,
    /// Desktop pointer mode: where the picture is, so the pointer's positions leave from the
    /// filter as well. None with a relative pointer, whose motion always does.
    pub(super) pointer: Option<PointerMap>,
}

/// What the main loop lends the filter.
#[derive(Default)]
struct Frozen {
    /// Some while the loop waits in the present.
    rules: Option<Rules>,
    /// The loop's controllers, from before its present until after it.
    pads: Option<Lent>,
    #[cfg(any(target_os = "windows", test))]
    moving: bool,
}

/// Filter-sent DOWN inputs, separate from `Frozen` so `take_sent_down` never blocks under `Loan::pads`.
#[derive(Default)]
struct SentDown {
    keys: HashSet<u16>,
    buttons: HashSet<u8>,
    physical_left: bool,
    remote_left: bool,
}

/// The main loop's controllers on loan.
struct Lent(Gamepads);

// SAFETY: another thread only calls `Gamepads::handle`, `Gamepads::mouse_active`,
// `Gamepads::mouse_next_tick_in`, and `Gamepads::update_mouse_at` on them (event fields,
// controller state, pure Rust mouse emulation, and the input queue; no SDL calls through
// controller handles), under `Frozen`'s lock, while the main loop waits in the present without them.
unsafe impl Send for Lent {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// How close a queued `SDL_EVENT_MOUSE_MOTION` must land to an `SDL_WarpMouseInWindow` target (in
/// window coordinates) to be consumed as its own warp echo (`nightjar#418`).
pub const WARP_ECHO_SLOP: f32 = 1.5;

/// Maximum time a recorded warp waits for its motion echo before expiring cleanly on platforms
/// that do not synthesize `SDL_EVENT_MOUSE_MOTION` for `SDL_WarpMouseInWindow`.
pub const WARP_ECHO_TTL: std::time::Duration = std::time::Duration::from_millis(250);

/// Maximum number of in-flight warp targets tracked simultaneously before evicting the oldest:
/// the controller mouse warps once a picture, and a Wayland compositor's echoes come later.
pub const MAX_PENDING_WARPS: usize = 32;

#[derive(Clone, Copy, Debug, Default)]
struct PendingWarpRing {
    /// The target of the warp SDL is inside of ([`PendingWarps::warp`]).
    warping: Option<(f32, f32)>,
    entries: [Option<(f32, f32, std::time::Instant)>; MAX_PENDING_WARPS],
    len: usize,
}

impl PendingWarpRing {
    fn prune(&mut self, now: std::time::Instant) {
        let mut write = 0;
        for read in 0..self.len {
            if let Some(entry @ (_, _, at)) = self.entries[read]
                && now.saturating_duration_since(at) <= WARP_ECHO_TTL
            {
                self.entries[write] = Some(entry);
                write += 1;
            }
        }
        for slot in &mut self.entries[write..self.len] {
            *slot = None;
        }
        self.len = write;
    }
}

/// Thread-safe bounded ring of recent in-stream `SDL_WarpMouseInWindow` targets shared between
/// [`DirectMotion`]'s SDL event filter and the main loop so delayed warp echoes are dropped
/// exactly once before reaching the remote PC or local overlays — even across relative capture
/// restoration (`nightjar#418`). They are dropped before anything reads their time: KWin stamps
/// them with the last real motion's, minutes ago.
///
/// The fast path checks a single `AtomicBool` so normal 1000+ Hz gameplay mouse motion pays zero
/// mutex or clock overhead when no warp is pending.
#[derive(Default)]
pub struct PendingWarps {
    has_pending: AtomicBool,
    ring: Mutex<PendingWarpRing>,
}

impl PendingWarps {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_pending.load(Ordering::Acquire)
    }

    /// Whether a warp's own motion may still come.
    pub fn expected(&self, now: std::time::Instant) -> bool {
        if self.is_empty() {
            return false;
        }
        let mut ring = lock(&self.ring);
        ring.prune(now);
        self.has_pending.store(ring.len > 0, Ordering::Release);
        ring.len > 0
    }

    pub fn clear(&self) {
        let mut ring = lock(&self.ring);
        *ring = PendingWarpRing::default();
        self.has_pending.store(false, Ordering::Release);
    }

    pub fn record(&self, x: f32, y: f32, now: std::time::Instant) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let mut guard = lock(&self.ring);
        let ring = &mut *guard;
        ring.prune(now);
        if ring.len == MAX_PENDING_WARPS {
            ring.entries.copy_within(1..MAX_PENDING_WARPS, 0);
            ring.len -= 1;
            ring.entries[ring.len] = None;
        }
        ring.entries[ring.len] = Some((x, y, now));
        ring.len += 1;
        self.has_pending.store(true, Ordering::Release);
    }

    /// Runs `warp`, which moves the pointer to `(x, y)`. On Wayland SDL reports the move itself,
    /// inside the call, and the compositor reports it once more later: the first is dropped here
    /// without using up the target, so the second still finds it. Dropping only one of the two
    /// would send the other to the PC, as an old position while the pointer has moved on.
    pub fn warp<R>(&self, x: f32, y: f32, now: std::time::Instant, warp: impl FnOnce() -> R) -> R {
        self.record(x, y, now);
        lock(&self.ring).warping = Some((x, y));
        let result = warp();
        lock(&self.ring).warping = None;
        result
    }

    /// Consumes a matching pending warp target (and any older targets ahead of it) for a
    /// non-touch/non-pen mouse motion at `(x, y)`. Invokes `now` only when at least one warp is
    /// pending.
    pub fn consume_motion_echo(
        &self,
        which: SDL_MouseID,
        x: f32,
        y: f32,
        now: impl FnOnce() -> std::time::Instant,
    ) -> bool {
        if !self.has_pending.load(Ordering::Acquire) {
            return false;
        }
        if matches!(which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) || !x.is_finite() || !y.is_finite()
        {
            return false;
        }
        let now = now();
        let near = |(wx, wy): (f32, f32)| {
            (x - wx).abs() <= WARP_ECHO_SLOP && (y - wy).abs() <= WARP_ECHO_SLOP
        };
        let mut guard = lock(&self.ring);
        let ring = &mut *guard;
        if ring.warping.is_some_and(near) {
            return true;
        }
        ring.prune(now);
        if let Some(idx) = ring.entries[..ring.len]
            .iter()
            .position(|entry| entry.is_some_and(|(wx, wy, _)| near((wx, wy))))
        {
            let remaining = ring.len - (idx + 1);
            if remaining > 0 {
                ring.entries.copy_within((idx + 1)..ring.len, 0);
            }
            for slot in &mut ring.entries[remaining..ring.len] {
                *slot = None;
            }
            ring.len = remaining;
            self.has_pending.store(ring.len > 0, Ordering::Release);
            return true;
        }
        self.has_pending.store(ring.len > 0, Ordering::Release);
        false
    }

    /// Returns `true` when `event` is a non-touch/non-pen `SDL_EVENT_MOUSE_MOTION` matching a
    /// pending warp target, consuming it once.
    pub fn consume_event_echo(&self, event: &SDL_Event, now: std::time::Instant) -> bool {
        // SAFETY: `event.r#type` is always readable; `event.motion` is read only when matched.
        unsafe {
            if SDL_EventType(event.r#type) != SDL_EVENT_MOUSE_MOTION {
                return false;
            }
            let m = event.motion;
            !preserved_motion(&m) && self.consume_motion_echo(m.which, m.x, m.y, || now)
        }
    }
}

trait InputSink {
    fn with_input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R;
}

impl InputSink for InputHandle {
    fn with_input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        self.input(f)
    }
}

struct Shared<I = InputHandle> {
    input: I,
    /// Captured, relative, focused: motion may leave from the filter.
    active: AtomicBool,
    /// Relative movement belongs to an opt-in right drag until the main loop releases it.
    camera_drag: AtomicBool,
    speed: AtomicU32,
    /// Touch arrives as synthetic mouse events (`SDL_TOUCH_MOUSEID`) too; when true they stay
    /// out of the direct filter (native touch or desktop/iOS touch engine handles the fingers).
    touch: bool,
    /// Pen arrives as synthetic mouse events (`SDL_PEN_MOUSEID`) too; suppressed only when native
    /// pen input (or iOS touch engine) handles the pen directly.
    pen_touch: bool,
    /// Touchpad contacts go to the PC: SDL's global mouse, where the touchpad's pointer comes
    /// from, stays on the main loop, which swallows it.
    touchpad: AtomicBool,
    /// True while the MCP agent safety/approval banner holds cursor release or owns an active
    /// pointer sequence: forces all mouse motion, clicks, and wheel turns onto the main loop so
    /// the filter never forwards them directly to the remote PC or prematurely bumps
    /// `human_input_epoch`.
    banner_pointer_isolated: AtomicBool,
    /// SDL button owned by the quick wheel, or INVALID when the wheel is off.
    radial_button: AtomicU32,
    remainder: Mutex<(f32, f32)>,
    /// The setting that sends the mouse's own motion (macOS).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    raw_wanted: bool,
    /// A mouse reports its own motion and the setting is on: that goes to the PC, and SDL's, which
    /// macOS has scaled by its tracking speed and pointer acceleration, does not.
    raw: AtomicBool,
    /// The mouse's own motion that waits behind a click or wheel turn the main loop has not sent.
    raw_pending: Mutex<(f32, f32)>,
    /// SDL's motion since the mouse last reported its own, see [`OtherPointer`].
    other_pointer: Mutex<OtherPointer>,
    /// Axis lock for fractional trackpad swipes shared between the direct filter and main loop.
    wheel_axis: Mutex<crate::sdl::ScrollAxisLock>,
    /// Clicks and wheel turns the main loop has not sent yet.
    ordered: AtomicU32,
    /// Pointer motion waits in SDL's queue for the main loop: in desktop pointer mode no position
    /// or click may pass it. Read again from the queue at each present ([`unsent_motion`]), since
    /// SDL drops queued motion without a word.
    unsent_motion: AtomicBool,
    /// Positions the filter sent, normalized: automatic mouse mode knows the PC's reports of them
    /// as echoes ([`DirectMotion::take_sent_positions`]).
    sent_positions: Mutex<VecDeque<(u16, u16)>>,
    /// Keys and focus barriers the main loop has not handled yet.
    queued: AtomicU32,
    /// Gamepad/joystick events the main loop has not handled yet (cleared on SDL gamepad flush).
    queued_pads: AtomicU32,
    frozen: Arc<Mutex<Frozen>>,
    /// While deciding and sending a shared left-button edge, take this before the input queue.
    /// The queue's callbacks do not read or mutate this lock.
    sent_down: Mutex<SentDown>,
    sent_direct: AtomicU64,
    sent_queued: AtomicU64,
    /// Keys, clicks, wheel turns and controller events that left from the filter.
    sent_input: AtomicU64,
    /// Monotonic session timestamp (µs) of the most recent active controller input seen by the filter,
    /// or of the main loop finding a controller held ([`Shared::keep_pads_in_use`]).
    last_pad_activity_us: Arc<AtomicU64>,
    /// Last check, including one that found every pad at rest.
    last_pad_check_us: AtomicU64,
    /// Lock-free epoch bumped with `Release` ordering whenever real physical human input arrives.
    human_input_epoch: AtomicU64,
    /// The part of `human_input_epoch` that wasn't mouse movement, counted before it.
    human_press_epoch: AtomicU64,
    /// Latch set when the human presses the physical `Ctrl+Alt+Esc` panic kill-switch chord.
    panic_kill_triggered: AtomicBool,
    pad_activity: Mutex<PadActivity>,
    /// Pending `SDL_WarpMouseInWindow` targets shared with the main loop (`nightjar#418`).
    pending_warps: Arc<PendingWarps>,
    /// tvOS absolute position from physical mouse events and our warps, independent of SDL touch.
    tracked_pointer: Mutex<Option<(f32, f32)>>,
    /// The pointer a controller's stick moves on this device while the PC's cursor is drawn here
    /// (`automatic_mouse.rs` seats and removes it). Locked last, after `frozen` and the input queue.
    stick: Mutex<Option<StickPointer>>,
    /// Split screen: this stream takes the keyboard and mouse, and every controller no other
    /// stream holds ([`DirectMotion::set_primary`]).
    primary: AtomicBool,
    /// Split screen: the controllers this stream holds, by SDL instance id
    /// ([`DirectMotion::set_pads`]): their events go to its filter.
    pad_ids: Mutex<Vec<u32>>,
}

/// Tells a trackpad, or a pointer another program moves, from the mouse that reports its own
/// motion: SDL's events name no device on a Mac, but only the mouse's come with its reports.
#[derive(Default)]
struct OtherPointer {
    /// SDL's motion events in a row without a report from the mouse, and when the first came.
    events: u32,
    since_ns: u64,
    moving: bool,
}

impl OtherPointer {
    /// SDL may see a movement before its report, and the reports may be held up for a moment:
    /// neither may send the same movement twice.
    const EVENTS: u32 = 4;
    const SPAN_NS: u64 = 40_000_000;

    /// SDL's motion event of `at_ns`: whether it belongs to a pointer without reports.
    fn moved(&mut self, at_ns: u64) -> bool {
        if self.events == 0 {
            self.since_ns = at_ns;
        }
        self.events = self.events.saturating_add(1);
        self.moving =
            self.events >= Self::EVENTS && at_ns.saturating_sub(self.since_ns) >= Self::SPAN_NS;
        self.moving
    }
}

/// Share the existing input state until Select goes up, even during stream teardown.
pub(super) trait RemoteRelease {
    fn release(&self, human: bool);
}

impl<I: InputSink> RemoteRelease for Shared<I> {
    fn release(&self, human: bool) {
        if human {
            self.note_human_press();
        }
        self.left_edge(true, false, false);
    }
}

impl<I: InputSink> Shared<I> {
    fn press_remote_left(self: &Arc<Self>) -> Arc<dyn RemoteRelease>
    where
        I: 'static,
    {
        self.note_human_press();
        self.left_edge(true, true, false);
        self.clone()
    }

    fn left_edge(&self, remote: bool, down: bool, from_filter: bool) {
        let mut state = lock(&self.sent_down);
        let was_held = state.physical_left || state.remote_left;
        if remote {
            state.remote_left = down;
        } else {
            state.physical_left = down;
            if from_filter || !down {
                set_sent(&mut state.buttons, mouse_button::LEFT, down);
            }
        }
        let held = state.physical_left || state.remote_left;
        if held != was_held {
            self.input.with_input(|q| {
                let _ = q.send_mouse_button(mouse_button::LEFT, held);
            });
        }
    }

    fn physical_click(&self, apple_tv: bool, button: u8, down: bool, from_filter: bool) {
        if apple_tv && button == mouse_button::LEFT {
            self.left_edge(false, down, from_filter);
        } else {
            if from_filter {
                set_sent(&mut lock(&self.sent_down).buttons, button, down);
            }
            self.input.with_input(|q| {
                let _ = q.send_mouse_button(button, down);
            });
        }
    }

    fn track_mouse_motion(&self, motion: SDL_MouseMotionEvent) {
        if !matches!(motion.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID)
            && motion.x.is_finite()
            && motion.y.is_finite()
        {
            *lock(&self.tracked_pointer) = Some((motion.x, motion.y));
        }
    }

    fn filter_wheel(&self, turn: (f32, f32)) -> (f32, f32) {
        lock(&self.wheel_axis).filter(turn, std::time::Instant::now())
    }

    fn take_sent_down(&self) -> (HashSet<u16>, HashSet<u8>) {
        let mut state = lock(&self.sent_down);
        if !state.physical_left {
            return take_sent_down_from(&mut state);
        }
        state.physical_left = false;
        state.buttons.remove(&mouse_button::LEFT);
        if !state.remote_left {
            self.input.with_input(|q| {
                let _ = q.send_mouse_button(mouse_button::LEFT, false);
            });
        }
        take_sent_down_from(&mut state)
    }

    fn send(&self, xrel: f32, yrel: f32, speed: f32) {
        let mut remainder = self.remainder.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((x, y)) = scale(&mut remainder, xrel, yrel, speed) {
            self.input.with_input(|q| {
                let _ = q.send_mouse_move(x, y);
            });
        }
    }

    /// The mouse's own motion goes to the PC now: the setting is on, a mouse reports it, and this
    /// stream takes relative motion.
    fn raw_now(&self) -> bool {
        self.raw.load(Ordering::Acquire)
            && self.active.load(Ordering::Acquire)
            && !self.banner_pointer_isolated.load(Ordering::Acquire)
    }

    /// Sends the mouse's own motion that waited behind a click. SDL's motion event for the same
    /// movement calls this, so it leaves in SDL's order.
    fn send_raw_pending(&self) {
        let (x, y) = std::mem::take(&mut *lock(&self.raw_pending));
        if x != 0.0 || y != 0.0 {
            self.send(x, y, f32::from_bits(self.speed.load(Ordering::Relaxed)));
        }
    }

    fn send_queued(&self, xrel: f32, yrel: f32, mouse_speed: u32) {
        if self.raw_now() && !lock(&self.other_pointer).moving {
            self.send_raw_pending();
            return;
        }
        self.send(xrel, yrel, speed_factor(mouse_speed));
        self.sent_queued.fetch_add(1, Ordering::Relaxed);
    }

    /// The mouse reported its own motion (GameController's queue). A click the main loop has not
    /// sent yet holds it back, as it does SDL's.
    #[cfg(any(target_os = "macos", test))]
    fn raw_moved(&self, dx: f32, dy: f32) {
        if !self.raw_now() {
            return;
        }
        if dx != 0.0 || dy != 0.0 {
            crate::screen_rest::person_did_something();
        }
        *lock(&self.other_pointer) = OtherPointer::default();
        let mut pending = lock(&self.raw_pending);
        pending.0 += dx;
        pending.1 += dy;
        if self.ordered.load(Ordering::Acquire) == 0 {
            let (x, y) = std::mem::take(&mut *pending);
            drop(pending);
            if x != 0.0 || y != 0.0 {
                self.human_input_epoch.fetch_add(1, Ordering::Release);
                self.sent_direct.fetch_add(1, Ordering::Relaxed);
                self.send(x, y, f32::from_bits(self.speed.load(Ordering::Relaxed)));
            }
        }
    }
}

impl<I> Shared<I> {
    fn set_primary(&self, primary: bool) {
        if !primary {
            // The other side has no wheel processing after the swap.
            self.radial_button.store(u32::MAX, Ordering::Release);
        }
        self.primary.store(primary, Ordering::Release);
    }

    fn set_active(&self, active: bool) {
        if self.active.swap(active, Ordering::AcqRel) != active {
            // What the mouse reported before the change belongs to the other mode.
            *lock(&self.raw_pending) = (0.0, 0.0);
        }
    }

    fn dispatched(&self, event: &SDL_Event) {
        release(&self.ordered, &self.queued, &self.queued_pads, event);
    }

    /// The mouse's position `at` went to the PC: automatic mouse mode will know its report, and a
    /// controller's stick goes on from there.
    fn pointer_sent(&self, at: (i16, i16, i16, i16)) {
        note_position(&mut lock(&self.sent_positions), at);
        if let Some(stick) = lock(&self.stick).as_mut() {
            stick.place(super::mouse_mode::sent_norm(at));
        }
    }

    /// Runs a controller-mouse tick with the pointer its stick moves here, if it may (`points`)
    /// and there is one, and keeps the positions it sent for [`DirectMotion::take_sent_positions`].
    fn with_stick<R>(&self, points: bool, tick: impl FnOnce(Option<&mut StickPointer>) -> R) -> R {
        let mut stick = lock(&self.stick);
        let mut pointer = stick.as_mut().filter(|_| points);
        let result = tick(pointer.as_deref_mut());
        if let Some(pointer) = pointer {
            let mut sent = lock(&self.sent_positions);
            for at in pointer.take_sent() {
                push_position(&mut sent, at);
            }
        }
        result
    }

    /// Keeps the controllers read at the pace in use while one is held as it is: it sends nothing, but
    /// its release or next move is no first input after a pause. Asks `held` only once the last input
    /// is old enough to matter.
    fn keep_pads_in_use(&self, now_us: u64, held: impl FnOnce() -> bool) {
        let last = self.last_pad_activity_us.load(Ordering::Relaxed);
        let checked = self.last_pad_check_us.load(Ordering::Relaxed);
        if now_us.saturating_sub(last) < POLL_ACTIVE_HOLD_US / 2
            || now_us.saturating_sub(checked) < POLL_ACTIVE_HOLD_US / 4
        {
            return;
        }
        self.last_pad_check_us.store(now_us, Ordering::Relaxed);
        if held() {
            self.last_pad_activity_us.store(now_us, Ordering::Relaxed);
        }
    }

    /// Counts a key, click, wheel turn or controller event of the human.
    fn note_human_press(&self) {
        self.human_press_epoch.fetch_add(1, Ordering::Release);
        self.human_input_epoch.fetch_add(1, Ordering::Release);
    }

    /// The mouse movements counted so far, captured ones too, which the main loop never sees. The
    /// presses are read second: a late one never looks like motion.
    fn mouse_motions(&self) -> u64 {
        let inputs = self.human_input_epoch.load(Ordering::Acquire);
        inputs.saturating_sub(self.human_press_epoch.load(Ordering::Acquire))
    }

    /// Runs `send` with what the main loop lent for its present; None while it lends nothing or
    /// holds the lock. Never waits: the filter may run under SDL's joystick lock, which the main
    /// loop may take while it holds this one.
    fn direct<R>(&self, send: impl FnOnce(Rules, &mut Frozen) -> Option<R>) -> Option<R> {
        let mut frozen = self.frozen.try_lock().ok()?;
        let rules = frozen.rules?;
        send(rules, &mut frozen)
    }
}

/// What the filter does with an event; the decision without SDL, for the tests.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// Sent here; SDL drops it.
    Sent,
    /// Queued for the main loop, marked so motion waits behind it.
    Ordered,
    /// Queued for the main loop as it is.
    Pass,
}

/// Whether motion is a mouse's own: not synthetic touch/pen when handled elsewhere, nor the
/// touchpad's while its contacts go to the PC. The main loop sorts those out.
fn own_pointer_for(which: SDL_MouseID, touch: bool, pen_touch: bool, touchpad: bool) -> bool {
    !super::input::suppressed_synthetic_mouse(which, touch, pen_touch)
        && !(touchpad && super::touchpad::pointer_from_touchpad(which))
}

/// Keeps a position the filter sent for [`DirectMotion::take_sent_positions`], only the newest
/// ones while the main loop does not ask.
fn note_position(sent: &mut VecDeque<(u16, u16)>, at: (i16, i16, i16, i16)) {
    push_position(sent, super::mouse_mode::sent_norm(at));
}

fn push_position(sent: &mut VecDeque<(u16, u16)>, at: (u16, u16)) {
    if sent.len() == SENT_POSITIONS {
        sent.pop_front();
    }
    sent.push_back(at);
}

/// Clicks and wheel turns are marked captured or not: one queued before the capture starts still
/// holds the first direct motion back.
fn verdict_for(
    kind: SDL_EventType,
    which: SDL_MouseID,
    active: bool,
    ordered: u32,
    touch: bool,
    pen_touch: bool,
    touchpad: bool,
) -> Verdict {
    let own = own_pointer_for(which, touch, pen_touch, touchpad);
    match kind {
        SDL_EVENT_MOUSE_MOTION if active && ordered == 0 && own => Verdict::Sent,
        SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP | SDL_EVENT_MOUSE_WHEEL => {
            Verdict::Ordered
        }
        _ => Verdict::Pass,
    }
}

#[cfg(test)]
fn verdict(
    kind: SDL_EventType,
    which: SDL_MouseID,
    active: bool,
    ordered: u32,
    touch: bool,
    touchpad: bool,
) -> Verdict {
    verdict_for(kind, which, active, ordered, touch, touch, touchpad)
}

/// Returns `true` for physical `Ctrl+Alt+Esc` (left or right Ctrl + left or right Alt + Escape).
pub fn is_panic_kill_chord(scancode: SDL_Scancode, mods: SDL_Keymod, down: bool) -> bool {
    let ctrl = (mods.0 & SDL_KMOD_CTRL.0) != 0;
    let alt = (mods.0 & SDL_KMOD_ALT.0) != 0;
    down && scancode == SDL_SCANCODE_ESCAPE && ctrl && alt
}

/// The key a key event sends from the filter; None leaves it to the main loop: nothing lent,
/// something queued ahead (`held`: clicks, then keys and controller events), a stream shortcut,
/// the panic kill chord, or a key without a Windows code.
fn direct_key(
    rules: Option<Rules>,
    held: (u32, u32),
    scancode: SDL_Scancode,
    mods: SDL_Keymod,
    down: bool,
) -> Option<KeyInput> {
    if is_panic_kill_chord(scancode, mods, down)
        || (down && crate::shortcuts_runtime::macro_digit(scancode, mods).is_some())
    {
        return None;
    }
    let keys = rules?.keys.filter(|_| held == (0, 0))?;
    if down
        && crate::shortcuts_runtime::key_action(crate::shortcuts::Scope::Stream, scancode, mods)
            .is_some()
    {
        return None;
    }
    key_input(
        scancode,
        mods,
        keys.system_keys,
        keys.right_alt_as_meta,
        keys.swap_macos_modifiers,
        keys.command_as_ctrl,
    )
    // With the system keys kept here, the main loop sends an Alt or Win up: it knows whether the
    // window still has the keyboard (`system_keys::masks_release`).
    .filter(|key| {
        down || keys.system_keys || super::system_keys::lone_after_press(key.code, 0).is_none()
    })
}

/// Whether a click or wheel turn leaves from the filter (`own`: a mouse's, not touch, pen or the
/// touchpad's, which the main loop sorts out; `banner_isolated`: true while the MCP agent banner
/// holds cursor release or owns an active pointer sequence; `unsent_motion`: the pointer's way to
/// the click still waits for the main loop, which matters where positions go out).
fn direct_click(
    rules: Option<Rules>,
    held: (u32, u32),
    own: bool,
    banner_isolated: bool,
    unsent_motion: bool,
) -> Option<ClickRules> {
    rules?.clicks.filter(|clicks| {
        own && !banner_isolated && held == (0, 0) && !(clicks.pointer.is_some() && unsent_motion)
    })
}

/// The position a pointer move at `at` (window units) sends from the filter in desktop pointer
/// mode; None leaves the move to the main loop. Like relative motion it waits for clicks
/// (`ordered`), and for moves the main loop has not sent: their older position would come last.
fn direct_position(
    rules: Rules,
    ordered: u32,
    own: bool,
    banner_isolated: bool,
    unsent_motion: bool,
    at: (f32, f32),
) -> Option<(i16, i16, i16, i16)> {
    let map = rules.clicks?.pointer?;
    let first = ordered == 0 && !unsent_motion;
    (first && own && !banner_isolated && at.0.is_finite() && at.1.is_finite())
        .then(|| map.reference(at.0, at.1))
}

thread_local! {
    // UIKit has no WarpMouse implementation: SDL emits this global mouse event inline.
    // Keep the guard on the calling thread so a real mouse on another thread stays live.
    static UIKIT_WARP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn uikit_warp_echo(apple_tv: bool, which: SDL_MouseID) -> bool {
    apple_tv && which == SDL_MouseID(0) && UIKIT_WARP.get()
}

/// Whether SDL's queue holds pointer motion the filter has not sent.
fn unsent_motion() -> bool {
    queued_mouse_motion(|event| unsent_pointer_event(cfg!(target_os = "tvos"), event))
}

/// Whether motion waiting in SDL belongs to the stream pointer rather than tvOS touch-mouse.
pub(super) fn mouse_motion_queued() -> bool {
    if cfg!(target_os = "tvos") {
        queued_mouse_motion(|event| !super::input::remote_touch_mouse_event(true, event))
    } else {
        // SAFETY: SDL's event queue is active.
        unsafe { SDL_HasEvent(SDL_EVENT_MOUSE_MOTION.0) }
    }
}

fn queued_mouse_motion(matches: impl FnMut(&SDL_Event) -> bool) -> bool {
    let kind = SDL_EVENT_MOUSE_MOTION.0;
    // SAFETY: looks at SDL's queue under its lock; without a buffer SDL only counts.
    let count = unsafe { SDL_PeepEvents(std::ptr::null_mut(), 0, SDL_PEEKEVENT, kind, kind) };
    if count <= 0 {
        return false;
    }
    let mut queued = vec![SDL_Event::default(); count as usize];
    // SAFETY: `queued` holds as many as asked for.
    let peeked = unsafe { SDL_PeepEvents(queued.as_mut_ptr(), count, SDL_PEEKEVENT, kind, kind) };
    queued
        .iter()
        .take(usize::try_from(peeked).unwrap_or(0))
        .any(matches)
}

fn unsent_pointer_event(apple_tv: bool, event: &SDL_Event) -> bool {
    !sent(event) && !super::input::remote_touch_mouse_event(apple_tv, event)
}

/// Whether a controller event goes to the lent controllers.
fn direct_pad(rules: Option<Rules>, held: (u32, u32)) -> bool {
    rules.is_some_and(|r| r.pads) && held == (0, 0)
}

/// Window events that act as a barrier: no direct motion, key, click or controller event after
/// them may pass until the main loop has drained the event and updated focus/capture state.
pub(super) fn is_barrier(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_WINDOW_FOCUS_LOST | SDL_EVENT_WINDOW_MINIMIZED | SDL_EVENT_WINDOW_HIDDEN
    )
}

/// Controller events `Gamepads::handle` turns into what the PC gets.
fn applies_to_pads(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_GAMEPAD_BUTTON_DOWN
            | SDL_EVENT_GAMEPAD_BUTTON_UP
            | SDL_EVENT_GAMEPAD_AXIS_MOTION
            | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
            | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
            | SDL_EVENT_GAMEPAD_TOUCHPAD_UP
            | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
            | SDL_EVENT_JOYSTICK_BATTERY_UPDATED
    )
}

/// The streams SDL's one event filter serves: a stream alone, or split screen's two sides.
fn served() -> &'static Mutex<Vec<Arc<Shared>>> {
    static SERVED: OnceLock<Mutex<Vec<Arc<Shared>>>> = OnceLock::new();
    SERVED.get_or_init(|| Mutex::new(Vec::new()))
}

/// The stream an event is for: a controller's goes to the stream that holds that controller, and
/// everything else (and a controller no stream holds) to the one that takes the keyboard and
/// mouse.
///
/// # Safety
/// `event` is an event SDL built.
unsafe fn served_by<I>(list: &[Arc<Shared<I>>], event: &SDL_Event) -> Option<Arc<Shared<I>>> {
    if list.len() > 1 {
        // SAFETY: the type, then the device member every joystick and gamepad event begins with.
        let kind = unsafe { event.r#type };
        if (SDL_EVENT_JOYSTICK_AXIS_MOTION.0..=SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED.0)
            .contains(&kind)
        {
            // SAFETY: as above.
            let pad = unsafe { event.gdevice.which.0 };
            if let Some(owner) = list.iter().find(|s| lock(&s.pad_ids).contains(&pad)) {
                return Some(owner.clone());
            }
        }
    }
    list.iter()
        .find(|s| s.primary.load(Ordering::Acquire))
        .or_else(|| list.first())
        .cloned()
}

unsafe extern "C" fn filter(_userdata: *mut c_void, event: *mut SDL_Event) -> bool {
    // SAFETY: SDL calls the filter with its own event. The stream is cloned out of the list, so
    // the list's lock is not held while it routes (a stream that ends meanwhile stays alive until
    // this event is routed).
    unsafe {
        let Some(shared) = served_by(&lock(served()), &*event) else {
            return true;
        };
        route(&shared, &mut *event)
    }
}

/// The tvOS diagnostic option that leaves forwarding on the main loop still discards
/// the synchronous SDL warp echo before it is queued.
unsafe extern "C" fn uikit_warp_filter(_userdata: *mut c_void, event: *mut SDL_Event) -> bool {
    // SAFETY: SDL calls the filter with a valid event, and the motion member matches its type.
    unsafe {
        if SDL_EventType((*event).r#type) == SDL_EVENT_MOUSE_MOTION
            && uikit_warp_echo(true, (*event).motion.which)
        {
            return false;
        }
        mark(&mut *event, 0, None);
        true
    }
}

/// True passes a marked event to the main loop. False omits it from the SDL queue.
///
/// # Safety
/// `event` is an event SDL built.
unsafe fn route(shared: &Shared, event: &mut SDL_Event) -> bool {
    // SAFETY: forwarded to `route_with_now` with a valid SDL event.
    unsafe { route_with_now(shared, event, std::time::Instant::now) }
}

/// Core filter implementation shared by SDL's callback and deterministic unit tests.
///
/// # Safety
/// `event` is an event SDL built.
unsafe fn route_with_now<I: InputSink>(
    shared: &Shared<I>,
    event: &mut SDL_Event,
    now: impl FnOnce() -> std::time::Instant,
) -> bool {
    // SAFETY: forwarded with the same event contract.
    unsafe { route_for_platform(shared, event, now, cfg!(target_os = "tvos")) }
}

unsafe fn route_for_platform<I: InputSink>(
    shared: &Shared<I>,
    event: &mut SDL_Event,
    now: impl FnOnce() -> std::time::Instant,
    apple_tv: bool,
) -> bool {
    // SAFETY: union members read by event type.
    unsafe {
        if super::input::remote_touch_mouse_event(apple_tv, event)
            || (apple_tv && crate::siri_remote::pointer_select(event))
        {
            mark(event, 0, None);
            return true;
        }
        let kind = SDL_EventType(event.r#type);
        let ordered = shared.ordered.load(Ordering::Acquire);
        let touchpad = shared.touchpad.load(Ordering::Acquire);
        let banner_isolated = shared.banner_pointer_isolated.load(Ordering::Acquire);
        // Fast-path 1000 Hz mouse motion before touching `queued` or `queued_pads`.
        if kind == SDL_EVENT_MOUSE_MOTION {
            // Drop delayed `SDL_WarpMouseInWindow` echoes BEFORE forwarding to the host or
            // queuing for the main loop — even after relative capture has been restored (`nightjar#418`).
            let m = event.motion;
            if uikit_warp_echo(apple_tv, m.which)
                || shared
                    .pending_warps
                    .consume_motion_echo(m.which, m.x, m.y, now)
            {
                return false;
            }
            crate::screen_rest::note_event(event);
            if apple_tv {
                shared.track_mouse_motion(m);
            }
            let raw = shared.raw.load(Ordering::Acquire)
                && !lock(&shared.other_pointer).moved(m.timestamp);
            if verdict_for(
                kind,
                m.which,
                shared.active.load(Ordering::Acquire) && !banner_isolated,
                ordered,
                shared.touch,
                shared.pen_touch,
                touchpad,
            ) == Verdict::Sent
            {
                shared.human_input_epoch.fetch_add(1, Ordering::Release);
                if raw {
                    shared.send_raw_pending();
                } else {
                    shared.send(
                        m.xrel,
                        m.yrel,
                        f32::from_bits(shared.speed.load(Ordering::Relaxed)),
                    );
                }
                shared.sent_direct.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            // Desktop pointer mode: the position goes now. The event stays for the main loop's own
            // use of the pointer, marked, and sends nothing there.
            let own = own_pointer_for(m.which, shared.touch, shared.pen_touch, touchpad);
            let position = shared.direct(|rules, _| {
                let at = direct_position(
                    rules,
                    ordered,
                    own,
                    banner_isolated,
                    shared.unsent_motion.load(Ordering::Acquire),
                    (m.x, m.y),
                )?;
                let (x, y, w, h) = at;
                shared
                    .input
                    .with_input(|q| q.send_mouse_position(x, y, w, h).is_ok())
                    .then(|| shared.pointer_sent(at))
            });
            if position.is_some() {
                shared.human_input_epoch.fetch_add(1, Ordering::Release);
                shared.sent_direct.fetch_add(1, Ordering::Relaxed);
                mark(event, SENT, None);
            } else {
                shared.unsent_motion.store(true, Ordering::Release);
                mark(event, 0, None);
            }
            return true;
        }
        crate::screen_rest::note_event(event);
        let held = (
            ordered,
            shared
                .queued
                .load(Ordering::Acquire)
                .saturating_add(shared.queued_pads.load(Ordering::Acquire)),
        );
        if verdict_for(
            kind,
            SDL_MouseID(0),
            shared.active.load(Ordering::Acquire) && !banner_isolated,
            ordered,
            shared.touch,
            shared.pen_touch,
            touchpad,
        ) == Verdict::Ordered
        {
            let own = !touchpad
                && !(kind != SDL_EVENT_MOUSE_WHEEL
                    && super::input::suppressed_synthetic_mouse(
                        event.button.which,
                        shared.touch,
                        shared.pen_touch,
                    ));
            let sent = shared.direct(|rules, _| {
                if rules.right_drag
                    && kind != SDL_EVENT_MOUSE_WHEEL
                    && event.button.button == SDL_BUTTON_RIGHT as u8
                {
                    return None;
                }
                let clicks = direct_click(
                    Some(rules),
                    held,
                    own,
                    banner_isolated,
                    shared.unsent_motion.load(Ordering::Acquire),
                )?;
                if kind == SDL_EVENT_MOUSE_WHEEL {
                    shared.input.with_input(|q| {
                        send_wheel(
                            &event.wheel,
                            clicks.shift_wheel_vertical,
                            clicks.scroll_speed,
                            |t| shared.filter_wheel(t),
                            q,
                        )
                    });
                } else if let Some(button) =
                    mouse_button_code(event.button.button, clicks.nav_buttons)
                {
                    shared.physical_click(apple_tv, button, event.button.down, true);
                }
                Some(())
            });
            if sent.is_some() {
                shared.note_human_press();
                shared.sent_input.fetch_add(1, Ordering::Relaxed);
                let stamp = SENT;
                #[cfg(any(target_os = "ios", test))]
                let stamp = if kind == SDL_EVENT_MOUSE_WHEEL {
                    stamp
                } else {
                    SENT_CLICK | u32::from(shared.sent_direct.load(Ordering::Relaxed) as u16)
                };
                mark(event, stamp, None);
            } else {
                mark(event, ORDERED, Some(&shared.ordered));
            }
            return true;
        }
        match kind {
            SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP if event.key.repeat => mark(event, 0, None),
            SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
                let k = event.key;
                shared.note_human_press();
                let sent = shared.direct(|rules, _| {
                    // Play/Pause opens the Control Center before later keys or pads can pass.
                    if super::input::remote_key(apple_tv, k.which) {
                        return None;
                    }
                    let key = direct_key(Some(rules), held, k.scancode, k.r#mod, k.down)?;
                    set_sent(&mut lock(&shared.sent_down).keys, key.code, k.down);
                    shared.input.with_input(|q| {
                        let _ =
                            q.send_keyboard(0x8000 | key.code, k.down, key.modifiers, key.flags);
                    });
                    Some(())
                });
                if sent.is_some() {
                    shared.sent_input.fetch_add(1, Ordering::Relaxed);
                    mark(event, SENT, None);
                } else if k.down && shared.camera_drag.load(Ordering::Acquire) {
                    // A shortcut can release the mouse or open the Control Center
                    // before the next SDL or raw movement reaches the PC.
                    mark_barrier(event, &shared.ordered, &shared.queued);
                } else {
                    mark(event, QUEUED, Some(&shared.queued));
                }
            }
            kind if applies_to_pads(kind) => {
                if lock(&shared.pad_activity).is_active(event) {
                    shared.note_human_press();
                    shared
                        .last_pad_activity_us
                        .store(nightjar_core::session::now_us(), Ordering::Relaxed);
                }
                if matches!(
                    kind,
                    SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP
                ) && shared.radial_button.load(Ordering::Acquire)
                    == u32::from(event.gbutton.button)
                {
                    mark(event, QUEUED_PAD, Some(&shared.queued_pads));
                    return true;
                }
                let applied = shared.direct(|rules, frozen| {
                    let Lent(pads) = frozen
                        .pads
                        .as_mut()
                        .filter(|_| direct_pad(Some(rules), held))?;
                    // A controller these controllers do not hold (split screen's other side's)
                    // waits for the main loop, which hands it to its own stream.
                    if !pads.pads.iter().any(|p| p.id == event.gdevice.which) {
                        return None;
                    }
                    let action = shared.input.with_input(|q| {
                        pads.handle_with_local_actions(&*event, rules.pads_local_actions, q)
                    });
                    if let Some(action) = action {
                        // Publish `queued_pads` BEFORE releasing `Frozen` so the controller poller
                        // thread cannot observe post-action state before `held` reflects it.
                        mark(event, acted_mark(action), Some(&shared.queued_pads));
                    }
                    Some(action)
                });
                match applied {
                    Some(None) => {
                        shared.sent_input.fetch_add(1, Ordering::Relaxed);
                        return false;
                    }
                    Some(Some(_)) => {}
                    None => mark(event, QUEUED_PAD, Some(&shared.queued_pads)),
                }
            }
            // A controller's later events wait until the main loop has opened or closed it.
            SDL_EVENT_GAMEPAD_ADDED => {
                shared.last_pad_check_us.store(0, Ordering::Relaxed);
                mark(event, QUEUED_PAD, Some(&shared.queued_pads));
            }
            SDL_EVENT_GAMEPAD_REMOVED => {
                shared.last_pad_check_us.store(0, Ordering::Relaxed);
                lock(&shared.pad_activity).remove_pad(event.gdevice.which.0);
                // SDL has sent this pad's releases. Its handle and slot stay put
                // until the window thread returns. Do not queue the other pad's
                // whole drag behind this removal. An arrival still waits.
                #[cfg(any(target_os = "windows", test))]
                if shared.frozen.try_lock().is_ok_and(|frozen| frozen.moving) {
                    mark(event, 0, None);
                    return true;
                }
                mark(event, QUEUED_PAD, Some(&shared.queued_pads));
            }
            kind if is_barrier(kind) => mark_barrier(event, &shared.ordered, &shared.queued),
            _ => mark(event, 0, None),
        }
        true
    }
}

fn acted_mark(action: Action) -> u32 {
    ACTED
        + ACTIONS
            .iter()
            .position(|a| *a == action)
            .expect("every action has a mark") as u32
}

fn action_of(mark: u32) -> Option<Action> {
    ACTIONS.get(mark.checked_sub(ACTED)? as usize).copied()
}

/// Marks a queued event and counts it when events wait behind it. Every event the filter lets
/// through is marked (0 for none): SDL builds events on the stack without clearing them, so a
/// mark left from an earlier event must not count as one.
fn mark(event: &mut SDL_Event, mark: u32, waits: Option<&AtomicU32>) {
    if let Some(count) = waits {
        count.fetch_add(1, Ordering::AcqRel);
    }
    event.common.reserved = mark;
}

fn mark_barrier(event: &mut SDL_Event, ordered: &AtomicU32, queued: &AtomicU32) {
    ordered.fetch_add(1, Ordering::AcqRel);
    queued.fetch_add(1, Ordering::AcqRel);
    event.common.reserved = BARRIER;
}

fn release_one(count: &AtomicU32) {
    let mut n = count.load(Ordering::Acquire);
    while n > 0 {
        match count.compare_exchange_weak(n, n - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(now) => n = now,
        }
    }
}

/// The main loop is done with `event`: a marked one no longer holds others back.
fn release(ordered: &AtomicU32, queued: &AtomicU32, queued_pads: &AtomicU32, event: &SDL_Event) {
    // SAFETY: every event starts with the common header.
    match unsafe { event.common.reserved } {
        ORDERED => release_one(ordered),
        QUEUED => release_one(queued),
        QUEUED_PAD => release_one(queued_pads),
        BARRIER => {
            release_one(ordered);
            release_one(queued);
        }
        mark if action_of(mark).is_some() => release_one(queued_pads),
        _ => {}
    }
}

/// Whether the filter sent this key, click, wheel turn or pointer position: the main loop keeps its
/// state and sends nothing.
pub fn sent(event: &SDL_Event) -> bool {
    // SAFETY: every event starts with the common header.
    let mark = unsafe { event.common.reserved };
    #[cfg(any(target_os = "ios", test))]
    if mark & 0xFFFF_0000 == SENT_CLICK {
        return true;
    }
    mark == SENT
}

/// Ordered clicks hold back direct motion until dispatched. Filtered
/// clicks instead carry the move counter sampled before SDL queued them.
#[cfg(any(target_os = "ios", test))]
pub(super) fn click_motion(event: &SDL_Event, (direct, queued): (u64, u64)) -> (u16, u64) {
    // SAFETY: every event starts with the common header.
    let mark = unsafe { event.common.reserved };
    let moves = if mark & 0xFFFF_0000 == SENT_CLICK {
        mark as u16
    } else {
        direct as u16
    };
    (moves, queued)
}

/// The action of a controller event the filter applied; the main loop only acts on it.
pub fn acted(event: &SDL_Event) -> Option<Action> {
    // SAFETY: every event starts with the common header.
    action_of(unsafe { event.common.reserved })
}

/// The main loop's controllers on loan for its present ([`DirectMotion::lend`]).
pub struct Loan(Arc<Mutex<Frozen>>);

impl Loan {
    /// The controllers for the loop's own drawing during the present; the filter leaves them
    /// alone meanwhile.
    pub fn pads(&self) -> Pads<'_> {
        Pads(lock(&self.0))
    }

    #[cfg(any(target_os = "windows", test))]
    pub(super) fn for_move(self) -> Self {
        lock(&self.0).moving = true;
        self
    }

    /// The controllers back, after the present.
    pub fn take_back(self) -> Gamepads {
        let mut frozen = lock(&self.0);
        #[cfg(any(target_os = "windows", test))]
        {
            frozen.moving = false;
        }
        frozen
            .pads
            .take()
            .expect("the controllers lent for the present")
            .0
    }
}

/// The lent controllers, locked for the main loop.
pub struct Pads<'a>(MutexGuard<'a, Frozen>);

impl Deref for Pads<'_> {
    type Target = Gamepads;
    fn deref(&self) -> &Gamepads {
        &self
            .0
            .pads
            .as_ref()
            .expect("the controllers lent for the present")
            .0
    }
}

impl DerefMut for Pads<'_> {
    fn deref_mut(&mut self) -> &mut Gamepads {
        &mut self
            .0
            .pads
            .as_mut()
            .expect("the controllers lent for the present")
            .0
    }
}

/// Sets what the loop lends for its present (None once it returns); true when the controllers
/// are to be read meanwhile.
fn freeze(frozen: &Mutex<Frozen>, rules: Option<Rules>) -> bool {
    let mut frozen = lock(frozen);
    frozen.rules = rules;
    rules.is_some_and(|r| r.pads)
        && frozen
            .pads
            .as_ref()
            .is_some_and(|Lent(pads)| !pads.pads.is_empty())
}

#[derive(Default)]
struct PollState {
    polling: bool,
    /// One hotplug scan, independent of the controllers lent during a present.
    discover: bool,
    quit: bool,
}

#[derive(Default)]
struct PollBarrierState {
    /// Active scoped `pause()` guards.
    paused: u32,
    /// True while SDL's gamepad subsystem is torn down or being re-initialized on Windows USB open.
    suspended: bool,
    /// Number of poller threads currently inside `SDL_UpdateJoysticks()`.
    in_update: u32,
}

/// Synchronization barrier guaranteeing that `nightjar-controllers` is never inside
/// `SDL_UpdateJoysticks()` while the main thread calls `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)` or
/// `SDL_InitSubSystem(SDL_INIT_GAMEPAD)`.
pub(crate) struct PollBarrier {
    state: Mutex<PollBarrierState>,
    changed: Condvar,
}

impl Default for PollBarrier {
    fn default() -> Self {
        Self::new()
    }
}

impl PollBarrier {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(PollBarrierState {
                paused: 0,
                suspended: false,
                in_update: 0,
            }),
            changed: Condvar::new(),
        }
    }

    /// Blocks until any in-flight joystick update completes and keeps new updates out until the
    /// returned guard drops.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pause(&self) -> PollPauseGuard<'_> {
        let mut state = lock(&self.state);
        state.paused = state.paused.saturating_add(1);
        while state.in_update > 0 {
            state = self.changed.wait(state).unwrap_or_else(|p| p.into_inner());
        }
        PollPauseGuard { barrier: self }
    }

    /// Marks SDL's gamepad subsystem suspended and waits for any in-flight `SDL_UpdateJoysticks()`
    /// call to return. Idempotent if already suspended.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn begin_suspend(&self) {
        let mut state = lock(&self.state);
        state.suspended = true;
        while state.in_update > 0 {
            state = self.changed.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// Clears the gamepad subsystem suspend flag so polling may resume.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn end_suspend(&self) {
        let mut state = lock(&self.state);
        state.suspended = false;
        self.changed.notify_all();
    }

    /// Enters a joystick update section if neither paused nor suspended; returns `None` otherwise.
    fn try_enter_update(&self) -> Option<UpdateGuard<'_>> {
        let mut state = lock(&self.state);
        if state.paused > 0 || state.suspended {
            return None;
        }
        state.in_update = state.in_update.saturating_add(1);
        Some(UpdateGuard { barrier: self })
    }
}

/// RAII guard returned by [`PollBarrier::pause`]; unpauses on drop.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct PollPauseGuard<'a> {
    barrier: &'a PollBarrier,
}

impl Drop for PollPauseGuard<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.barrier.state);
        state.paused = state.paused.saturating_sub(1);
        self.barrier.changed.notify_all();
    }
}

pub(crate) struct UpdateGuard<'a> {
    barrier: &'a PollBarrier,
}

impl Drop for UpdateGuard<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.barrier.state);
        state.in_update = state.in_update.saturating_sub(1);
        if state.in_update == 0 {
            self.barrier.changed.notify_all();
        }
    }
}

fn global_poll_barrier() -> &'static Arc<PollBarrier> {
    static BARRIER: OnceLock<Arc<PollBarrier>> = OnceLock::new();
    BARRIER.get_or_init(|| Arc::new(PollBarrier::new()))
}

/// Clears `queued_pads` across every live served stream (single stream or both Split Screen
/// sides) after `SDL_FlushEvents` discards queued joystick/gamepad events.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn clear_served_queued_pads<I>(list: &[Arc<Shared<I>>]) {
    for shared in list {
        shared.queued_pads.store(0, Ordering::Release);
    }
}

/// Flushes queued SDL joystick/gamepad events and resets every live [`DirectMotion`]'s
/// `queued_pads` counter so discarded gamepad events never leak `queued` and block direct input.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn flush_gamepad_events() {
    // SAFETY: called on the main thread while `PollBarrier` has suspended gamepad polling.
    unsafe {
        SDL_FlushEvents(
            SDL_EVENT_JOYSTICK_AXIS_MOTION.0,
            SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED.0,
        );
    }
    clear_served_queued_pads(&lock(served()));
}

/// Enters an SDL gamepad/HID operation section if the gamepad subsystem is not currently
/// suspended (e.g. during Windows `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)` for USB forwarding).
/// Keeps `begin_gamepad_subsystem_suspend` waiting until the returned guard drops.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn try_enter_gamepad_subsystem() -> Option<UpdateGuard<'static>> {
    global_poll_barrier().try_enter_update()
}

/// Pauses `nightjar-controllers` and waits for any in-flight `SDL_UpdateJoysticks()` to finish
/// before `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)` tears down SDL's gamepad subsystem on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn begin_gamepad_subsystem_suspend() {
    global_poll_barrier().begin_suspend();
}

/// Resumes `nightjar-controllers` after `SDL_InitSubSystem(SDL_INIT_GAMEPAD)` completes.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn end_gamepad_subsystem_suspend() {
    global_poll_barrier().end_suspend();
}

/// RAII guard that ensures [`end_gamepad_subsystem_suspend`] runs when `resume_after_usb_open`
/// returns (including early error returns).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct ResumeGamepadPollerGuard;

impl Drop for ResumeGamepadPollerGuard {
    fn drop(&mut self) {
        end_gamepad_subsystem_suspend();
    }
}

/// The thread that reads the controllers while the main loop waits in the present: their events
/// go through the filter on it.
struct Poller {
    state: Arc<(Mutex<PollState>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Poller {
    fn start(direct_shared: Arc<Shared>) -> Option<Self> {
        let state = Arc::new((Mutex::new(PollState::default()), Condvar::new()));
        let shared = state.clone();
        let shared_barrier = global_poll_barrier().clone();
        match std::thread::Builder::new()
            .name("nightjar-controllers".into())
            .spawn(move || poll_controllers(&shared, &direct_shared, &shared_barrier))
        {
            Ok(thread) => Some(Self {
                state,
                thread: Some(thread),
            }),
            Err(e) => {
                eprintln!(
                    "nightjar: controllers wait for the main loop: no thread to read them ({e})"
                );
                None
            }
        }
    }

    #[cfg(any(target_os = "windows", test))]
    fn discover(&self) {
        let (state, wake) = &*self.state;
        lock(state).discover = true;
        wake.notify_one();
    }

    fn set(&self, polling: bool) {
        let (state, wake) = &*self.state;
        let mut state = lock(state);
        if state.polling != polling {
            state.polling = polling;
            wake.notify_one();
        }
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        let (state, wake) = &*self.state;
        lock(state).quit = true;
        wake.notify_one();
        // Waited for without a limit: stuck in SDL it holds the lock every later controller call
        // needs, and its events must not reach a filter that is gone. The log names it.
        let _watch = nightjar_core::hang::HangWatch::start(
            "the controller thread (nightjar-controllers)",
            |line| eprintln!("nightjar: {line}"),
        );
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("nightjar: the controller thread panicked");
        }
    }
}

/// Advances lent controller-emulated mouse ticks under `frozen` (non-blocking `try_lock`) when
/// `read_held() == (0, 0)` and `rules.pads` is active. Rechecks `read_held()` after acquiring
/// `frozen` AND again inside `with_input` (after acquiring the potentially blocking input queue
/// lock) immediately before advancing mouse state so focus barriers, queued keys, or controller
/// actions published concurrently cannot be overtaken. Returns the remaining delay until the next
/// 250 Hz tick when controller mouse emulation is active and eligible to send directly, or `None`.
fn tick_frozen_controller_mouse(
    frozen: &Mutex<Frozen>,
    read_held: impl Fn() -> (u32, u32),
    now: std::time::Instant,
    with_input: impl FnOnce(bool, &mut dyn FnMut(&mut InputQueue, Option<&mut StickPointer>)),
) -> Option<std::time::Duration> {
    if read_held() != (0, 0) {
        return None;
    }
    let mut guard = frozen.try_lock().ok()?;
    let rules = guard.rules?;
    if !direct_pad(Some(rules), read_held()) {
        return None;
    }
    let Lent(pads) = guard.pads.as_mut()?;
    if !pads.mouse_active() {
        return None;
    }
    if pads.mouse_next_tick_in(now) == Some(std::time::Duration::ZERO) {
        if !direct_pad(Some(rules), read_held()) {
            return None;
        }
        let mut ticked = false;
        with_input(rules.stick_points, &mut |q, stick| {
            // Recheck after acquiring the input queue lock so a focus barrier or queued key that
            // arrived while waiting on the lock cannot be overtaken by a direct mouse tick.
            if !direct_pad(Some(rules), read_held()) {
                return;
            }
            pads.update_mouse_at(now, stick, q);
            ticked = true;
        });
        ticked.then(|| pads.mouse_next_tick_in(now)).flatten()
    } else {
        pads.mouse_next_tick_in(now)
    }
}

/// Advances lent controller-emulated mouse ticks from the controller poller thread while the main
/// loop blocks inside `present`. Returns the remaining delay until the next 250 Hz tick when
/// controller mouse emulation is active and eligible to send directly, or `None` otherwise.
fn tick_lent_controller_mouse(
    shared: &Shared,
    now: std::time::Instant,
) -> Option<std::time::Duration> {
    let read_held = || {
        (
            shared.ordered.load(Ordering::Acquire),
            shared
                .queued
                .load(Ordering::Acquire)
                .saturating_add(shared.queued_pads.load(Ordering::Acquire)),
        )
    };
    tick_frozen_controller_mouse(&shared.frozen, read_held, now, |points, run| {
        shared
            .input
            .input(|q| shared.with_stick(points, |stick| run(q, stick)));
    })
}

fn poll_loop(
    state: &(Mutex<PollState>, Condvar),
    last_pad_us: &AtomicU64,
    barrier: &PollBarrier,
    mut update: impl FnMut() -> Option<std::time::Duration>,
    mut sleep: impl FnMut(u64),
) {
    let (state, wake) = state;
    loop {
        {
            let mut state = lock(state);
            while !state.polling && !state.discover && !state.quit {
                state = wake.wait(state).unwrap_or_else(|p| p.into_inner());
            }
            if state.quit {
                return;
            }
            state.discover = false;
        }
        let sleep_ns = if let Some(_in_update) = barrier.try_enter_update() {
            let mouse_next = update();
            poller_sleep_ns_with_mouse(
                nightjar_core::session::now_us(),
                last_pad_us.load(Ordering::Relaxed),
                mouse_next,
            )
        } else {
            POLL_IDLE_NS
        };
        sleep(sleep_ns);
    }
}

/// Raises the calling thread as SDL's high priority, for the threads that read devices (`what`).
fn raise_current_thread(what: &str) {
    // SAFETY: sets this thread's priority.
    if !unsafe { SDL_SetCurrentThreadPriority(SDL_THREAD_PRIORITY_HIGH) } {
        let sdl = crate::sdl::error();
        // A Flatpak or other unprivileged Linux process may not lower its nice value, and SDL's
        // own attempt failed: the shared fallback asks the desktop portal and RealtimeKit, at
        // the decode thread's level.
        #[cfg(target_os = "linux")]
        match nightjar_core::priority::raise_current_thread(
            nightjar_core::priority::ThreadLevel::Decode,
        ) {
            Ok(Some(raised)) => eprintln!("nightjar: raised the {what} thread to {raised}"),
            Ok(None) => {}
            Err(e) => {
                eprintln!("nightjar: the {what} thread keeps normal priority: {sdl}; {e}")
            }
        }
        #[cfg(not(target_os = "linux"))]
        eprintln!("nightjar: the {what} thread keeps normal priority: {sdl}");
    }
}

fn poll_controllers(state: &(Mutex<PollState>, Condvar), shared: &Shared, barrier: &PollBarrier) {
    raise_current_thread("controller");
    poll_loop(
        state,
        &shared.last_pad_activity_us,
        barrier,
        // SAFETY: SDL updates joysticks from any thread; their events go through the filter here.
        // `PollBarrier` guarantees the main thread is not tearing down or re-initializing
        // `SDL_INIT_GAMEPAD` concurrently. Afterward, any due 250 Hz controller-mouse tick runs on
        // the lent `Gamepads` so blocking presents never stall stick-driven cursor motion.
        || {
            unsafe { SDL_UpdateJoysticks() };
            tick_lent_controller_mouse(shared, std::time::Instant::now())
        },
        // SAFETY: plain high-resolution timer sleep (no CPU busy-spin).
        |sleep_ns| unsafe { SDL_DelayNS(sleep_ns) },
    );
}

/// Whether SDL's keyboard grab is on while this stream's hook runs: only when the grab is wanted
/// but the hook could not start. SDL's hook beside it would be the first one Windows asks, and it
/// answers only between the main loop's waits in the present.
#[cfg_attr(not(windows), allow(dead_code))]
fn sdl_grab(grab: bool, hooked: bool) -> bool {
    grab && !hooked
}

/// A window's HWND and SDL id, for the hook.
#[cfg(windows)]
fn window_ids(window: *mut SDL_Window) -> (isize, SDL_WindowID) {
    // SAFETY: a live window.
    unsafe {
        (
            SDL_GetPointerProperty(
                SDL_GetWindowProperties(window),
                SDL_PROP_WINDOW_WIN32_HWND_POINTER,
                std::ptr::null_mut(),
            ) as isize,
            SDL_GetWindowID(window),
        )
    }
}

/// The filter for one stream; removed when dropped.
pub struct DirectMotion {
    shared: Arc<Shared>,
    motion_enabled: bool,
    /// Keys, clicks and controllers may leave from the filter during the present.
    direct_input: bool,
    poller: Option<Poller>,
    /// Reads the keyboard and the mouse while the main loop waits in the present.
    #[cfg(target_os = "linux")]
    input_thread: Option<input_thread::InputThread<input_thread::SdlDevices>>,
    /// Takes the keyboard from Windows while it is grabbed, the shell's shortcuts included.
    #[cfg(windows)]
    shell_keys: Option<super::system_keys::ShellKeyHook>,
    /// The hook takes the keyboard now, so its keys come through the hook's thread.
    #[cfg(windows)]
    keys_hooked: bool,
    #[cfg(windows)]
    tab_guard: bool,
    /// Gives the Mac's global shortcuts back when the stream or this filter drops.
    #[cfg(target_os = "macos")]
    mac_system_keys: Option<super::system_keys::macos::MacSystemKeysGuard>,
}

impl DirectMotion {
    /// Installs the filter, unless `NIGHTJAR_DIRECT_MOTION=0` (measurement only) keeps all input
    /// on the main loop; `NIGHTJAR_DIRECT_INPUT=0` (measurement only) keeps keys, clicks and
    /// controllers there. `raw_mouse` is the setting that sends the mouse's own motion (macOS);
    /// `wheel` filters the wheel's turns for this PC.
    pub fn new(
        input: InputHandle,
        touch: bool,
        pen_touch: bool,
        raw_mouse: bool,
        wheel: crate::sdl::ScrollAxisLock,
    ) -> Self {
        let shared = Arc::new(Shared {
            input,
            active: AtomicBool::new(false),
            camera_drag: AtomicBool::new(false),
            speed: AtomicU32::new(1.0f32.to_bits()),
            touch,
            pen_touch,
            touchpad: AtomicBool::new(false),
            banner_pointer_isolated: AtomicBool::new(false),
            radial_button: AtomicU32::new(u32::MAX),
            remainder: Mutex::new((0.0, 0.0)),
            raw_wanted: raw_mouse,
            raw: AtomicBool::new(false),
            raw_pending: Mutex::new((0.0, 0.0)),
            other_pointer: Mutex::default(),
            wheel_axis: Mutex::new(wheel),
            ordered: AtomicU32::new(0),
            unsent_motion: AtomicBool::new(false),
            sent_positions: Mutex::new(VecDeque::new()),
            queued: AtomicU32::new(0),
            queued_pads: AtomicU32::new(0),
            frozen: Arc::new(Mutex::new(Frozen::default())),
            sent_down: Mutex::new(SentDown::default()),
            sent_direct: AtomicU64::new(0),
            sent_queued: AtomicU64::new(0),
            sent_input: AtomicU64::new(0),
            last_pad_check_us: AtomicU64::new(0),
            last_pad_activity_us: Arc::new(AtomicU64::new(0)),
            human_input_epoch: AtomicU64::new(0),
            human_press_epoch: AtomicU64::new(0),
            panic_kill_triggered: AtomicBool::new(false),
            pad_activity: Mutex::new(PadActivity::default()),
            pending_warps: Arc::new(PendingWarps::new()),
            tracked_pointer: Mutex::new(None),
            stick: Mutex::new(None),
            primary: AtomicBool::new(true),
            pad_ids: Mutex::new(Vec::new()),
        });
        let motion_enabled =
            std::env::var("NIGHTJAR_DIRECT_MOTION").map_or(true, |v| v.trim() != "0");
        let direct_input = motion_enabled
            && std::env::var("NIGHTJAR_DIRECT_INPUT").map_or(true, |v| v.trim() != "0");
        let mut poller = None;
        #[cfg(target_os = "linux")]
        let mut input_thread = None;
        if motion_enabled {
            // The main loop's once-per-refresh pace used to merge a 4 or 8 kHz mouse's reports;
            // now the queue does, at most one packet per 0.5 ms.
            shared
                .input
                .input(|q| q.set_relative_motion_floor(FAST_MOUSE_FLOOR));
            lock(served()).push(shared.clone());
            // SAFETY: the filter reads only the served list, which outlives it.
            unsafe { SDL_SetEventFilter(Some(filter), std::ptr::null_mut()) };
            #[cfg(target_os = "macos")]
            if shared.raw_wanted {
                raw_mouse::start(&shared);
            }
        } else {
            if cfg!(target_os = "tvos") {
                lock(served()).push(shared.clone());
                // SAFETY: the filter examines just the supplied event.
                unsafe { SDL_SetEventFilter(Some(uikit_warp_filter), std::ptr::null_mut()) };
            }
            eprintln!("nightjar: mouse motion through the main loop (NIGHTJAR_DIRECT_MOTION=0)");
        }
        if direct_input {
            poller = Poller::start(shared.clone());
            #[cfg(target_os = "linux")]
            match input_thread::start() {
                Ok(thread) => input_thread = Some(thread),
                Err(why) => {
                    eprintln!("nightjar: keys, clicks and mouse motion wait out V-Sync: {why}")
                }
            }
        } else if motion_enabled {
            eprintln!(
                "nightjar: keys, clicks and controllers through the main loop (NIGHTJAR_DIRECT_INPUT=0)"
            );
        }
        Self {
            shared,
            motion_enabled,
            direct_input,
            poller,
            #[cfg(target_os = "linux")]
            input_thread,
            #[cfg(windows)]
            shell_keys: None,
            #[cfg(windows)]
            keys_hooked: false,
            #[cfg(windows)]
            tab_guard: false,
            #[cfg(target_os = "macos")]
            mac_system_keys: None,
        }
    }

    /// Applies the session's trackpad scroll-axis lock to a wheel turn.
    pub(super) fn filter_wheel(&self, turn: (f32, f32)) -> (f32, f32) {
        self.shared.filter_wheel(turn)
    }

    /// The keyboard grab ("Send system keys" while captured) changed: this stream's own hook
    /// takes the keyboard from Windows while it is on and hands the keys to SDL (`system_keys`).
    /// Returns whether SDL's grab should do that instead: on Linux, or without the hook.
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub fn keyboard_grab(&mut self, window: *mut SDL_Window, grab: bool) -> bool {
        #[cfg(windows)]
        {
            if grab && self.shell_keys.is_none() {
                match super::system_keys::ShellKeyHook::start() {
                    Ok(hook) => {
                        eprintln!(
                            "nightjar: system keys: the keyboard hook takes the keyboard while grabbed"
                        );
                        self.shell_keys = Some(hook);
                    }
                    Err(error) => eprintln!(
                        "nightjar: system keys through SDL's grab: keyboard hook: {error}"
                    ),
                }
            }
            self.keys_hooked = grab && self.shell_keys.is_some();
            if let Some(hook) = &mut self.shell_keys {
                let (hwnd, id) = window_ids(window);
                hook.set(grab, hwnd, id);
                return sdl_grab(grab, true);
            }
        }
        grab
    }

    /// macOS: the stream holds the keyboard in `window` (its live SDL window) or no longer does.
    /// The guard keeps ownership until this filter drops, so the Mac's global shortcuts are
    /// restored even if `Streaming::finish` is bypassed.
    #[cfg(target_os = "macos")]
    pub fn set_mac_system_keys(&mut self, window: *mut SDL_Window, held: bool) {
        if held {
            // SAFETY: a live window on the main thread; SDL owns its NSWindow for the window's life.
            let cocoa_window = unsafe {
                SDL_GetPointerProperty(
                    SDL_GetWindowProperties(window),
                    SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                    std::ptr::null_mut(),
                )
            };
            self.mac_system_keys
                .get_or_insert_with(super::system_keys::macos::MacSystemKeysGuard::new);
            super::system_keys::macos::hold(cocoa_window, true);
        } else {
            super::system_keys::macos::hold(std::ptr::null_mut(), false);
        }
    }

    /// Whether the hook keeps the Tab of a stream hotkey Windows would take without the grab
    /// (`system_keys::tab_guard`); checked once per pass, it costs nothing until it changes. The
    /// hook starts for it only when it turns on.
    #[cfg(windows)]
    pub fn tab_guard(&mut self, window: *mut SDL_Window, on: bool) {
        if on == self.tab_guard {
            return;
        }
        self.tab_guard = on;
        if on && self.shell_keys.is_none() {
            match super::system_keys::ShellKeyHook::start() {
                Ok(hook) => {
                    eprintln!(
                        "nightjar: system keys: the keyboard hook keeps the Tab of Ctrl+Alt+Shift+Tab"
                    );
                    self.shell_keys = Some(hook);
                }
                Err(error) => {
                    eprintln!("nightjar: Ctrl+Alt+Shift+Tab stays Windows': keyboard hook: {error}")
                }
            }
        }
        if let Some(hook) = &mut self.shell_keys {
            let (hwnd, id) = window_ids(window);
            hook.guard(on, hwnd, id);
        }
    }

    pub(super) fn set_camera_drag(&self, active: bool) {
        self.shared.camera_drag.store(active, Ordering::Release);
    }

    /// Whether motion may leave from the filter: captured, relative and focused.
    pub fn set_active(&self, active: bool, mouse_speed: u32) {
        self.shared
            .speed
            .store(speed_factor(mouse_speed).to_bits(), Ordering::Relaxed);
        let active = active && self.motion_enabled;
        self.shared.set_active(active);
    }

    /// Touchpad contacts go to the PC from now on: the touchpad's pointer moves stay on the main
    /// loop, which tells them from the mouse's.
    pub fn touchpad_contacts(&self) {
        self.shared.touchpad.store(true, Ordering::Release);
    }

    /// Isolates pointer motion, clicks, and wheel turns onto the main loop while the MCP agent
    /// banner holds cursor release or owns an active pointer sequence so the filter never forwards
    /// them directly to the remote PC.
    pub fn set_banner_pointer_isolated(&self, isolated: bool) {
        self.shared
            .banner_pointer_isolated
            .store(isolated, Ordering::Release);
    }

    /// Relative motion the main loop handles (the filter let it through).
    pub fn send(&self, xrel: f32, yrel: f32, mouse_speed: u32) {
        self.shared.send_queued(xrel, yrel, mouse_speed);
    }

    pub(super) fn is_primary(&self) -> bool {
        self.shared.primary.load(Ordering::Acquire)
    }

    pub(super) fn press_remote_left(&self) -> Arc<dyn RemoteRelease> {
        self.shared.press_remote_left()
    }

    pub(super) fn physical_left(&self) -> bool {
        cfg!(target_os = "tvos") && lock(&self.shared.sent_down).physical_left
    }

    pub(super) fn physical_click(&self, button: u8, down: bool) {
        self.shared
            .physical_click(cfg!(target_os = "tvos"), button, down, false);
    }

    pub(super) fn track_unfiltered_motion(&self, motion: SDL_MouseMotionEvent) {
        if cfg!(target_os = "tvos") && !self.motion_enabled {
            self.shared.track_mouse_motion(motion);
        }
    }

    pub(super) fn tracked_pointer(&self) -> Option<(f32, f32)> {
        *lock(&self.shared.tracked_pointer)
    }

    pub(super) fn forget_tracked_pointer(&self) {
        *lock(&self.shared.tracked_pointer) = None;
    }

    /// Split screen: whether this stream takes the keyboard and mouse (and every controller no
    /// other stream holds) in the filter.
    pub fn set_primary(&self, primary: bool) {
        self.shared.set_primary(primary);
    }

    /// Split screen: the controllers this stream holds, whose events its filter takes.
    pub fn set_pads(&self, ids: impl IntoIterator<Item = u32>) {
        let mut held = lock(&self.shared.pad_ids);
        held.clear();
        held.extend(ids);
    }

    /// A click, key or controller event handled by the main loop no longer holds others back.
    pub fn dispatched(&self, event: &SDL_Event) {
        self.shared.dispatched(event);
    }

    /// Leave both edges of just the selected button to the main loop's hold and chord timer.
    pub fn set_radial_button(&self, button: Option<SDL_GamepadButton>) {
        self.shared
            .radial_button
            .store(button.map_or(u32::MAX, |b| b.0 as u32), Ordering::Release);
    }

    /// Lends the controllers until [`Loan::take_back`], around the main loop's present.
    pub fn lend(&self, pads: Gamepads) -> Loan {
        lock(&self.shared.frozen).pads = Some(Lent(pads));
        Loan(self.shared.frozen.clone())
    }

    /// Around the present's wait: what the main loop would do with keys, clicks and controllers
    /// meanwhile, then None once it returns. Controllers are read while it waits.
    pub fn presenting(&self, rules: Option<Rules>) {
        if !self.direct_input {
            return;
        }
        // The keyboard and the mouse go to their thread after the rules are lent and come back
        // before they are taken, so every event it handles goes by them.
        #[cfg(target_os = "linux")]
        if let (Some(thread), None) = (&self.input_thread, rules) {
            thread.close();
        }
        if rules
            .and_then(|rules| rules.clicks)
            .is_some_and(|clicks| clicks.pointer.is_some())
        {
            // Pointer moves come from this thread alone until the rules are lent.
            self.shared
                .unsent_motion
                .store(unsent_motion(), Ordering::Release);
        }
        let poll = freeze(&self.shared.frozen, rules);
        if let Some(poller) = &self.poller {
            poller.set(poll);
        }
        #[cfg(target_os = "linux")]
        if let (Some(thread), Some(Rules { keys: Some(_), .. })) = (&self.input_thread, rules) {
            thread.open();
        }
        #[cfg(windows)]
        self.read_in_waits(rules);
    }

    /// Whether this thread reads the window's input in its waits until the rules come back: only
    /// where it brings some the filter sends, so a wait stays a plain sleep for everyone else.
    #[cfg(windows)]
    fn read_in_waits(&self, rules: Option<Rules>) {
        // Windows already owns the queue inside a move, resize or system menu.
        if super::win_modal::active() {
            waits::queue::close();
            return;
        }
        let touchpad = self.shared.touchpad.load(Ordering::Acquire);
        let pointer =
            rules.and_then(|rules| waits::through_main_thread(rules, self.keys_hooked, touchpad));
        // SAFETY: on the main thread; keys are lent only while the stream's window has them.
        let window = unsafe { SDL_GetKeyboardFocus() };
        match pointer {
            Some(pointer) if !window.is_null() => waits::queue::open(window_ids(window).0, pointer),
            _ => waits::queue::close(),
        }
    }

    /// How many moves left from the filter and from the main loop.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.shared.sent_direct.load(Ordering::Relaxed),
            self.shared.sent_queued.load(Ordering::Relaxed),
        )
    }

    /// How many keys, clicks, wheel turns and controller events left from the filter.
    pub fn input_count(&self) -> u64 {
        self.shared.sent_input.load(Ordering::Relaxed)
    }

    /// Queue a Windows hotplug scan on the guarded controller thread. If direct input is
    /// disabled or that thread is unavailable, the caller still needs to poll SDL itself.
    #[cfg(target_os = "windows")]
    pub fn request_pad_discovery(&self) -> bool {
        let Some(poller) = &self.poller else {
            return false;
        };
        if poller
            .thread
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
        {
            return false;
        }
        poller.discover();
        true
    }

    /// Monotonic session timestamp (µs) of the last active controller input seen by the filter, or of
    /// the main loop finding one held (0 if none).
    pub fn last_pad_activity_us(&self) -> u64 {
        self.shared.last_pad_activity_us.load(Ordering::Relaxed)
    }

    /// Once per main loop pass: a held button, stick or trigger (`held`) keeps the controllers at the
    /// pace in use, here and through [`Self::last_pad_activity_us`] on the main loop.
    pub fn keep_pads_in_use(&self, held: impl FnOnce() -> bool) {
        self.shared
            .keep_pads_in_use(nightjar_core::session::now_us(), held);
    }

    /// Monotonic epoch bumped whenever real physical human input passes through `DirectMotion`
    /// or `Streaming::handle_event`. Lock-free single atomic read.
    pub fn human_input_epoch(&self) -> u64 {
        self.shared.human_input_epoch.load(Ordering::Acquire)
    }

    /// The part of [`Self::human_input_epoch`] that wasn't mouse movement. Read it second.
    pub fn human_press_epoch(&self) -> u64 {
        self.shared.human_press_epoch.load(Ordering::Acquire)
    }

    /// How many mouse movements there were, for TV remote mode's pointer.
    pub(super) fn mouse_motions(&self) -> u64 {
        self.shared.mouse_motions()
    }

    /// The positions the filter sent since the last call, oldest first, normalized like the PC's.
    pub(super) fn take_sent_positions(&self) -> VecDeque<(u16, u16)> {
        std::mem::take(&mut *lock(&self.shared.sent_positions))
    }

    /// Records physical human input from the main event loop.
    pub fn note_human_input(&self) {
        self.shared.note_human_press();
    }

    /// Records mouse movement from the main event loop (single lock-free atomic add).
    pub fn note_human_motion(&self) {
        self.shared
            .human_input_epoch
            .fetch_add(1, Ordering::Release);
    }

    /// Records a physical gamepad event only when it exceeds the `PadActivity` deadzone/jitter filter.
    pub fn note_pad_human_input(&self, event: &SDL_Event) {
        if lock(&self.shared.pad_activity).is_active(event) {
            self.shared.note_human_press();
        }
    }

    /// Latches that the human pressed the physical `Ctrl+Alt+Esc` panic kill-switch chord.
    pub fn trigger_panic_kill(&self) {
        self.shared
            .panic_kill_triggered
            .store(true, Ordering::Release);
    }

    /// Returns whether the panic kill-switch latch is currently set (without clearing it).
    pub fn panic_kill_triggered(&self) -> bool {
        self.shared.panic_kill_triggered.load(Ordering::Acquire)
    }

    /// Atomically reads and clears the panic kill-switch latch.
    pub fn take_panic_kill(&self) -> bool {
        self.shared
            .panic_kill_triggered
            .swap(false, Ordering::AcqRel)
    }

    /// Takes keys and mouse buttons sent DOWN directly by the filter so `raise_all_keys()` releases them.
    pub fn take_sent_down(&self) -> (HashSet<u16>, HashSet<u8>) {
        self.shared.take_sent_down()
    }
    /// Takes held Windows keys (`VK_LWIN`/`VK_RWIN`) sent DOWN by the filter so consumed stream
    /// hotkeys can release them while other modifiers are still held.
    pub fn take_sent_win_keys(&self) -> [Option<u16>; 2] {
        take_sent_win_keys_from(&self.shared.sent_down)
    }
    pub fn is_sent_key_down(&self, code: u16) -> bool {
        lock(&self.shared.sent_down).keys.contains(&code)
    }
    pub fn is_sent_button_down(&self, button: u8) -> bool {
        lock(&self.shared.sent_down).buttons.contains(&button)
    }
    /// Runs `f` with the filter's currently held keys and mouse buttons without cloning.
    pub fn with_sent_down<R>(&self, f: impl FnOnce(&HashSet<u16>, &HashSet<u8>) -> R) -> R {
        let d = lock(&self.shared.sent_down);
        f(&d.keys, &d.buttons)
    }
    /// Whether the filter sent a press that is still down, its event perhaps not handled yet.
    pub fn any_sent_button_down(&self) -> bool {
        !lock(&self.shared.sent_down).buttons.is_empty()
    }
    pub fn clear_sent_key(&self, code: u16) {
        lock(&self.shared.sent_down).keys.remove(&code);
    }
    pub fn clear_sent_button(&self, button: u8) {
        lock(&self.shared.sent_down).buttons.remove(&button);
    }

    /// Moves this device's pointer with `warp`, whose own motion events are dropped here and on
    /// the main loop, never sent ([`PendingWarps::warp`], `nightjar#418`).
    pub fn warp<R>(&self, x: f32, y: f32, warp: impl FnOnce() -> R) -> R {
        if cfg!(target_os = "tvos") {
            *lock(&self.shared.tracked_pointer) = Some((x, y));
            let previous = UIKIT_WARP.replace(true);
            let result = warp();
            UIKIT_WARP.set(previous);
            return result;
        }
        self.shared
            .pending_warps
            .warp(x, y, std::time::Instant::now(), warp)
    }

    /// The pointer a controller's stick moves on this device; None while it moves the PC's cursor
    /// with relative moves.
    pub(super) fn stick(&self) -> MutexGuard<'_, Option<StickPointer>> {
        lock(&self.shared.stick)
    }

    /// Runs a controller-mouse tick on the main loop ([`Shared::with_stick`]).
    pub(super) fn with_stick<R>(
        &self,
        points: bool,
        tick: impl FnOnce(Option<&mut StickPointer>) -> R,
    ) -> R {
        self.shared.with_stick(points, tick)
    }

    /// The main loop sent the mouse's position `at` (normalized): the stick goes on from there.
    pub(super) fn stick_goes_on_from(&self, at: (u16, u16)) {
        if let Some(stick) = lock(&self.shared.stick).as_mut() {
            stick.place(at);
        }
    }

    /// Consumes a matching pending warp echo on the main-loop fallback path (for example
    /// when `NIGHTJAR_DIRECT_MOTION=0` leaves SDL's event filter uninstalled).
    pub fn consume_warp_echo(&self, event: &SDL_Event) -> bool {
        self.shared
            .pending_warps
            .consume_event_echo(event, std::time::Instant::now())
    }

    /// Forgets the pending warps: relative input starts, or a stream begins or ends.
    pub fn clear_pending_warps(&self) {
        self.shared.pending_warps.clear();
    }

    /// Shared handle to the pending warp-echo guard.
    pub fn pending_warps(&self) -> &Arc<PendingWarps> {
        &self.shared.pending_warps
    }
}

fn set_sent<T: Eq + std::hash::Hash>(set: &mut HashSet<T>, item: T, down: bool) {
    if down {
        set.insert(item);
    } else {
        set.remove(&item);
    }
}

fn take_sent_down_from(d: &mut SentDown) -> (HashSet<u16>, HashSet<u8>) {
    (std::mem::take(&mut d.keys), std::mem::take(&mut d.buttons))
}

fn take_sent_win_keys_from(sent_down: &Mutex<SentDown>) -> [Option<u16>; 2] {
    let mut d = lock(sent_down);
    [d.keys.take(&0x5B), d.keys.take(&0x5C)]
}

impl Drop for DirectMotion {
    fn drop(&mut self) {
        // The threads that read devices end first: none of their events reach a filter that is gone.
        self.poller = None;
        #[cfg(target_os = "linux")]
        {
            self.input_thread = None;
        }
        if self.motion_enabled || cfg!(target_os = "tvos") {
            #[cfg(target_os = "macos")]
            if self.shared.raw_wanted {
                raw_mouse::stop();
            }
            let empty = {
                let mut served = lock(served());
                served.retain(|s| !Arc::ptr_eq(s, &self.shared));
                served.is_empty()
            };
            if empty {
                // SAFETY: SDL takes the filter lock, so no call is running once this returns.
                unsafe { SDL_SetEventFilter(None, std::ptr::null_mut()) };
            }
        }
        #[cfg(windows)]
        {
            waits::queue::close();
            self.shell_keys = None;
        }
        #[cfg(target_os = "macos")]
        {
            self.mac_system_keys = None;
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod stick_tests;

#[cfg(test)]
mod sc26_warp_echo_tests {
    use super::*;
    use nightjar_core::control::HostCapabilities;
    use std::time::{Duration, Instant};

    pub(super) struct TestInput(Mutex<InputQueue>);

    impl TestInput {
        pub(super) fn new() -> Self {
            let mut queue = InputQueue::new(&HostCapabilities::default());
            let mut packets = Vec::new();
            // Drain initial `EnableHaptics` packet enqueued on `InputQueue::new`.
            queue.drain(Instant::now(), false, &mut packets);
            Self(Mutex::new(queue))
        }

        pub(super) fn drain_packets(&self, now: Instant) -> Vec<nightjar_core::input::InputPacket> {
            let mut packets = Vec::new();
            lock(&self.0).drain(now, false, &mut packets);
            packets
        }
    }

    impl InputSink for TestInput {
        fn with_input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
            f(&mut lock(&self.0))
        }
    }

    pub(super) fn test_shared(active: bool) -> Shared<TestInput> {
        Shared {
            input: TestInput::new(),
            active: AtomicBool::new(active),
            camera_drag: AtomicBool::new(false),
            speed: AtomicU32::new(1.0f32.to_bits()),
            touch: true,
            pen_touch: true,
            touchpad: AtomicBool::new(false),
            banner_pointer_isolated: AtomicBool::new(false),
            radial_button: AtomicU32::new(u32::MAX),
            remainder: Mutex::new((0.0, 0.0)),
            raw_wanted: false,
            raw: AtomicBool::new(false),
            raw_pending: Mutex::new((0.0, 0.0)),
            other_pointer: Mutex::default(),
            wheel_axis: Mutex::default(),
            ordered: AtomicU32::new(0),
            unsent_motion: AtomicBool::new(false),
            sent_positions: Mutex::new(VecDeque::new()),
            queued: AtomicU32::new(0),
            queued_pads: AtomicU32::new(0),
            frozen: Arc::new(Mutex::new(Frozen::default())),
            sent_down: Mutex::new(SentDown::default()),
            sent_direct: AtomicU64::new(0),
            sent_queued: AtomicU64::new(0),
            sent_input: AtomicU64::new(0),
            last_pad_check_us: AtomicU64::new(0),
            last_pad_activity_us: Arc::new(AtomicU64::new(0)),
            human_input_epoch: AtomicU64::new(0),
            human_press_epoch: AtomicU64::new(0),
            panic_kill_triggered: AtomicBool::new(false),
            pad_activity: Mutex::new(PadActivity::default()),
            pending_warps: Arc::new(PendingWarps::new()),
            tracked_pointer: Mutex::new(None),
            stick: Mutex::new(None),
            primary: AtomicBool::new(true),
            pad_ids: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn motion_event(
        which: SDL_MouseID,
        x: f32,
        y: f32,
        xrel: f32,
        yrel: f32,
    ) -> SDL_Event {
        // SAFETY: all-zero `SDL_Event` is a valid C union value.
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.motion = SDL_MouseMotionEvent {
            r#type: SDL_EVENT_MOUSE_MOTION,
            which,
            x,
            y,
            xrel,
            yrel,
            ..Default::default()
        };
        ev
    }

    #[test]
    fn captured_drag_keeps_its_motion_between_button_events_queued_during_a_present() {
        let shared = test_shared(true);
        lock(&shared.frozen).rules = Some(Rules {
            clicks: Some(ClickRules {
                nav_buttons: true,
                shift_wheel_vertical: false,
                scroll_speed: 100,
                pointer: None,
            }),
            ..Default::default()
        });
        let mouse = SDL_MouseID(7);
        let button = |down| SDL_Event {
            button: SDL_MouseButtonEvent {
                r#type: if down {
                    SDL_EVENT_MOUSE_BUTTON_DOWN
                } else {
                    SDL_EVENT_MOUSE_BUTTON_UP
                },
                which: mouse,
                button: SDL_BUTTON_LEFT as u8,
                down,
                ..Default::default()
            },
        };
        let mut press = button(true);
        let mut drag = motion_event(mouse, 1.0, 0.0, 1.0, 0.0);
        let mut release = button(false);
        // SAFETY: each SDL event has its matching union member initialized.
        unsafe {
            assert!(route_with_now(&shared, &mut press, Instant::now));
            assert!(!route_with_now(&shared, &mut drag, Instant::now));
            assert!(route_with_now(&shared, &mut release, Instant::now));
        }
        assert!(sent(&press) && sent(&release));
        let after = (shared.sent_direct.load(Ordering::Relaxed), 0);
        assert_eq!(click_motion(&press, after), (0, 0));
        assert_eq!(click_motion(&release, after), (1, 0));

        lock(&shared.frozen).rules = None;
        let mut queued = button(true);
        // SAFETY: the button is a valid SDL mouse button event.
        assert!(unsafe { route_with_now(&shared, &mut queued, Instant::now) });
        assert!(!sent(&queued));
        assert_eq!(click_motion(&queued, (1, 2)), (1, 2));
    }

    #[test]
    fn direct_motion_drops_delayed_sc26_warp_echo_after_capture_restoration_and_forwards_real_motion()
     {
        let shared = test_shared(false);
        let t0 = Instant::now();

        // 1. Local overlay (e.g. virtual keyboard) is open (`active == false`): SC26 trackpad
        //    warps the cursor and records its target in the shared guard.
        shared.pending_warps.record(1089.6, 475.2, t0);
        assert!(!shared.pending_warps.is_empty());

        // 2. Overlay closes and relative capture is restored (`active == true`, mirroring
        //    `Streaming::set_capture` -> `direct_motion.set_active(true, ...)`).
        shared.active.store(true, Ordering::Release);

        // Touch/pen synthetic mouse events at the warp coordinate must NOT consume the pending
        // SC26 warp target.
        for synth_id in [SDL_TOUCH_MOUSEID, SDL_PEN_MOUSEID] {
            let mut synth = motion_event(synth_id, 1090.0, 475.0, 0.0, 0.0);
            let queued =
                unsafe { route_with_now(&shared, &mut synth, || t0 + Duration::from_millis(4)) };
            assert!(
                queued,
                "touch/pen synthetic motion stays on main loop without consuming SC26 warp"
            );
            assert!(!shared.pending_warps.is_empty());
        }

        // 3. Delayed SC26 `SDL_WarpMouseInWindow` echo enters SDL's event filter AFTER capture
        //    restoration, carrying rounded coordinates and a huge relative jump: DirectMotion
        //    MUST consume and drop it (`false`) with zero remote packets sent and zero epoch bump!
        let mut warp_echo = motion_event(SDL_MouseID(1), 1090.0, 475.0, 129.6, -64.8);
        let kept_for_main_loop =
            unsafe { route_with_now(&shared, &mut warp_echo, || t0 + Duration::from_millis(8)) };
        assert!(
            !kept_for_main_loop,
            "DirectMotion filter must drop matching SC26 warp echo so neither DirectMotion nor main loop forwards it"
        );
        assert!(
            shared
                .input
                .drain_packets(t0 + Duration::from_millis(10))
                .is_empty(),
            "delayed SC26 warp echo must emit zero remote mouse motion packets"
        );
        assert_eq!(shared.sent_direct.load(Ordering::Relaxed), 0);
        assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 0);
        assert!(shared.pending_warps.is_empty());

        // 4. Subsequent real physical mouse motion (even at the same coordinate) forwards normally!
        let mut real_move = motion_event(SDL_MouseID(1), 1090.0, 475.0, 12.0, -7.0);
        let kept_real =
            unsafe { route_with_now(&shared, &mut real_move, || t0 + Duration::from_millis(12)) };
        assert!(
            !kept_real,
            "real captured motion leaves directly from filter"
        );
        let packets = shared.input.drain_packets(t0 + Duration::from_millis(15));
        assert_eq!(
            packets.len(),
            1,
            "next real mouse motion after consumed warp echo must forward normally"
        );
        assert_eq!(shared.sent_direct.load(Ordering::Relaxed), 1);
        assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 1);
        assert_eq!(shared.human_press_epoch.load(Ordering::Acquire), 0);

        // 5. Shared single-consume: if main-loop path consumes the echo first (e.g. filter
        //    disabled via NIGHTJAR_DIRECT_MOTION=0), DirectMotion forwards the next real motion.
        let t1 = t0 + Duration::from_millis(30);
        shared.pending_warps.record(320.0, 240.0, t1);
        let main_echo = motion_event(SDL_MouseID(1), 320.5, 239.5, 50.0, -20.0);
        assert!(
            shared
                .pending_warps
                .consume_event_echo(&main_echo, t1 + Duration::from_millis(5))
        );
        assert!(shared.pending_warps.is_empty());
        let mut after_main = motion_event(SDL_MouseID(1), 320.5, 239.5, 6.0, 4.0);
        let kept_after_main =
            unsafe { route_with_now(&shared, &mut after_main, || t1 + Duration::from_millis(8)) };
        assert!(!kept_after_main);
        assert_eq!(
            shared
                .input
                .drain_packets(t1 + Duration::from_millis(10))
                .len(),
            1
        );

        // 6. Unmatched warp expires cleanly past WARP_ECHO_TTL (250 ms) so later real
        //    motion at the exact same coordinate forwards normally.
        let t2 = t1 + Duration::from_millis(20);
        shared.pending_warps.record(600.0, 400.0, t2);
        let mut post_ttl = motion_event(SDL_MouseID(1), 600.0, 400.0, 9.0, -3.0);
        let kept_post_ttl = unsafe {
            route_with_now(&shared, &mut post_ttl, || {
                t2 + WARP_ECHO_TTL + Duration::from_millis(10)
            })
        };
        assert!(!kept_post_ttl);
        assert_eq!(
            shared
                .input
                .drain_packets(t2 + WARP_ECHO_TTL + Duration::from_millis(15))
                .len(),
            1,
            "post-TTL real mouse motion must forward normally"
        );
        assert!(shared.pending_warps.is_empty());

        // 7. The bounded ring evicts the oldest, and `clear()` drops all pending targets.
        let t3 = t2 + Duration::from_secs(1);
        for i in 0..(MAX_PENDING_WARPS + 2) {
            shared.pending_warps.record((i as f32) * 50.0, 100.0, t3);
        }
        // Entry 0 (0.0, 100.0) and entry 1 (50.0, 100.0) were evicted; entry 2 (100.0, 100.0) remains.
        let evicted = motion_event(SDL_MouseID(1), 0.0, 100.0, 4.0, 0.0);
        assert!(
            !shared
                .pending_warps
                .consume_event_echo(&evicted, t3 + Duration::from_millis(1))
        );
        let retained = motion_event(SDL_MouseID(1), 100.0, 100.0, 4.0, 0.0);
        assert!(
            shared
                .pending_warps
                .consume_event_echo(&retained, t3 + Duration::from_millis(2))
        );
        shared.pending_warps.clear();
        assert!(shared.pending_warps.is_empty());
    }
}

#[cfg(test)]
mod split_screen_filter_tests {
    use super::*;

    struct Nothing;

    impl InputSink for Nothing {
        fn with_input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
            let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
            f(&mut queue)
        }
    }

    fn stream(primary: bool, pads: &[u32]) -> Arc<Shared<Nothing>> {
        let shared = Shared {
            input: Nothing,
            active: AtomicBool::new(false),
            camera_drag: AtomicBool::new(false),
            speed: AtomicU32::new(1.0f32.to_bits()),
            touch: false,
            pen_touch: false,
            touchpad: AtomicBool::new(false),
            banner_pointer_isolated: AtomicBool::new(false),
            radial_button: AtomicU32::new(u32::MAX),
            remainder: Mutex::new((0.0, 0.0)),
            raw_wanted: false,
            raw: AtomicBool::new(false),
            raw_pending: Mutex::new((0.0, 0.0)),
            other_pointer: Mutex::default(),
            wheel_axis: Mutex::default(),
            ordered: AtomicU32::new(0),
            queued: AtomicU32::new(0),
            queued_pads: AtomicU32::new(0),
            frozen: Arc::new(Mutex::new(Frozen::default())),
            sent_down: Mutex::new(SentDown::default()),
            sent_direct: AtomicU64::new(0),
            sent_queued: AtomicU64::new(0),
            sent_input: AtomicU64::new(0),
            last_pad_check_us: AtomicU64::new(0),
            last_pad_activity_us: Arc::new(AtomicU64::new(0)),
            human_input_epoch: AtomicU64::new(0),
            panic_kill_triggered: AtomicBool::new(false),
            pad_activity: Mutex::new(PadActivity::default()),
            pending_warps: Arc::new(PendingWarps::new()),
            tracked_pointer: Mutex::new(None),
            stick: Mutex::new(None),
            unsent_motion: AtomicBool::new(false),
            sent_positions: Mutex::new(VecDeque::new()),
            human_press_epoch: AtomicU64::new(0),
            primary: AtomicBool::new(primary),
            pad_ids: Mutex::new(pads.to_vec()),
        };
        Arc::new(shared)
    }

    fn pad_event(kind: SDL_EventType, pad: u32) -> SDL_Event {
        SDL_Event {
            gbutton: SDL_GamepadButtonEvent {
                r#type: kind,
                which: SDL_JoystickID(pad),
                ..Default::default()
            },
        }
    }

    #[test]
    fn each_controller_goes_to_the_side_that_holds_it() {
        let first = stream(true, &[3]);
        let second = stream(false, &[7, 9]);
        let list = [first.clone(), second.clone()];
        // SAFETY: events built here.
        unsafe {
            let to = |e: &SDL_Event| served_by(&list, e).unwrap();
            assert!(Arc::ptr_eq(
                &to(&pad_event(SDL_EVENT_GAMEPAD_BUTTON_DOWN, 7)),
                &second
            ));
            assert!(Arc::ptr_eq(
                &to(&pad_event(SDL_EVENT_GAMEPAD_AXIS_MOTION, 9)),
                &second
            ));
            assert!(Arc::ptr_eq(
                &to(&pad_event(SDL_EVENT_GAMEPAD_BUTTON_DOWN, 3)),
                &first
            ));
            // A controller no side holds yet (just plugged in), and every key, go to the side
            // with the keyboard and mouse.
            assert!(Arc::ptr_eq(
                &to(&pad_event(SDL_EVENT_GAMEPAD_ADDED, 11)),
                &first
            ));
            let key = SDL_Event {
                key: SDL_KeyboardEvent {
                    r#type: SDL_EVENT_KEY_DOWN,
                    ..Default::default()
                },
            };
            assert!(Arc::ptr_eq(&to(&key), &first));
            // The keyboard's side may be either.
            first.primary.store(false, Ordering::Release);
            second.primary.store(true, Ordering::Release);
            assert!(Arc::ptr_eq(&to(&key), &second));
        }
    }

    #[test]
    fn a_stream_alone_takes_everything() {
        let alone = stream(true, &[]);
        let list = [alone.clone()];
        // SAFETY: an event built here.
        let to = unsafe { served_by(&list, &pad_event(SDL_EVENT_GAMEPAD_BUTTON_DOWN, 5)) };
        assert!(Arc::ptr_eq(&to.unwrap(), &alone));
        let none: [Arc<Shared<Nothing>>; 0] = [];
        // SAFETY: as above.
        assert!(
            unsafe { served_by(&none, &pad_event(SDL_EVENT_GAMEPAD_BUTTON_DOWN, 5)) }.is_none()
        );
    }

    #[test]
    fn macos_raw_mouse_motion_updates_human_epoch_and_direct_counter() {
        let shared = stream(true, &[]);
        shared.raw.store(true, Ordering::Release);
        shared.active.store(true, Ordering::Release);

        // Zero motion does not spuriously bump preemption epoch or counters.
        let done = crate::screen_rest::done_so_far();
        shared.raw_moved(0.0, 0.0);
        assert_eq!(crate::screen_rest::done_so_far(), done);
        assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 0);
        assert_eq!(shared.sent_direct.load(Ordering::Relaxed), 0);

        // Non-zero raw motion sent immediately updates both human preemption epoch and sent_direct.
        shared.raw_moved(4.0, -2.0);
        assert_eq!(crate::screen_rest::done_so_far(), done + 1);
        assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 1);
        assert_eq!(shared.sent_direct.load(Ordering::Relaxed), 1);

        // Motion held behind an ordered click does not count as sent yet.
        shared.ordered.store(1, Ordering::Release);
        shared.raw_moved(3.0, 1.0);
        assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 1);
        assert_eq!(shared.sent_direct.load(Ordering::Relaxed), 1);
        assert_eq!(*lock(&shared.raw_pending), (3.0, 1.0));

        // Banner pointer isolation blocks raw_moved completely.
        shared.ordered.store(0, Ordering::Release);
        shared
            .banner_pointer_isolated
            .store(true, Ordering::Release);
        shared.raw_moved(5.0, 5.0);
        assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 1);
        assert_eq!(shared.sent_direct.load(Ordering::Relaxed), 1);
    }
}
