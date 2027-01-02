//! Gamepad-emulated mouse cursor and controller touchpad pointer/scrolling translation.

use std::time::{Duration, Instant};

use nightjar_core::input::{
    InputQueue,
    packets::{button, mouse_button},
};
use nightjar_policy::controller::state_machine::{
    MOUSE_EMULATION_REPORT_PERIOD_MS, ScrollStick, mouse_tick_step,
};
use nightjar_policy::stick_pointer::StickPointer;

use crate::config::AnalogScrolling;
use crate::gamepad::Report;

/// Nominal period of [`mouse_tick_step`] deltas in `nightjar-policy` (10 ms).
const POLICY_PERIOD: Duration = Duration::from_millis(MOUSE_EMULATION_REPORT_PERIOD_MS as u64);

/// Target period between desktop controller mouse-emulation ticks (4 ms / 250 Hz).
/// Faster than 120 Hz (8.33 ms) and 240 Hz (4.17 ms) refreshes so every frame gets fresh cursor
/// motion without 100 Hz vs 120 Hz beat-frequency judder, while scaling deltas against
/// [`POLICY_PERIOD`] keeps travel speed identical to Android.
pub const TICK_PERIOD: Duration = Duration::from_millis(4);

/// Scales fractional mouse or scroll deltas into whole integer counts while carrying over the
/// sub-pixel remainder between ticks (matching Android's `MouseDeltaAccumulator`).
#[derive(Default)]
struct DeltaAccumulator {
    remainder: f32,
}

#[inline(always)]
fn floor_f32(x: f32) -> f32 {
    if x.abs() < 8_388_608.0 {
        // SAFETY: `x.abs() < 2^23` excludes NaN, Inf, and any out-of-range value for `i32`.
        let i = unsafe { x.to_int_unchecked::<i32>() };
        let f = i as f32;
        if f > x { (i - 1) as f32 } else { f }
    } else {
        x
    }
}

#[inline(always)]
fn fract_f32(x: f32) -> f32 {
    if x.abs() < 8_388_608.0 {
        // SAFETY: `x.abs() < 2^23` excludes NaN, Inf, and any out-of-range value for `i32`.
        x - (unsafe { x.to_int_unchecked::<i32>() }) as f32
    } else {
        x.fract()
    }
}

impl DeltaAccumulator {
    fn scale(&mut self, delta: f32, factor: f32) -> i16 {
        let scaled = delta * factor + self.remainder;
        // Match Java's Math.round (floor(x + 0.5), ties toward +infinity) so a -0.5 remainder
        // followed by zero input on a stationary axis stays at 0 instead of oscillating -1/+1.
        let whole = floor_f32(scaled + 0.5);
        self.remainder = scaled - whole;
        whole.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
    }

    fn reset(&mut self) {
        self.remainder = 0.0;
    }
}

/// Scales one [`mouse_tick_step`] delta (defined per [`POLICY_PERIOD`]) by actual elapsed time
/// since the previous tick, clamped to `[0.1, 5.0]` so travel speed stays constant across 250 Hz
/// ticks and occasional wake jitter.
fn dt_compensation(last_tick: Option<Instant>, now: Instant) -> f32 {
    let nominal_ratio = TICK_PERIOD.as_nanos() as f32 / POLICY_PERIOD.as_nanos() as f32;
    let Some(last) = last_tick else {
        return nominal_ratio;
    };
    let elapsed_ns = now.saturating_duration_since(last).as_nanos() as f32;
    if elapsed_ns <= 0.0 {
        return nominal_ratio;
    }
    (elapsed_ns / POLICY_PERIOD.as_nanos() as f32).clamp(0.1, 5.0)
}

/// The settings and the picture a tick goes by.
#[derive(Clone, Copy, Debug)]
pub struct TickRules {
    pub scrolling: AnalogScrolling,
    pub precision: bool,
    /// 0 is the default speed.
    pub sensitivity_percent: u32,
    /// The picture's shorter side; 0 where a stick may turn a game's view
    /// (`nightjar_policy::controller::state_machine::mouse_picture_speed`).
    pub lines: i32,
}

#[derive(Default)]
pub struct Mouse {
    pub active: bool,
    /// Switched on from the stream menu, which works when holding Start is off in the settings.
    from_menu: bool,
    start: Option<Instant>,
    last_tick: Option<Instant>,
    move_accum_x: DeltaAccumulator,
    move_accum_y: DeltaAccumulator,
    scroll_accum_v: DeltaAccumulator,
    scroll_accum_h: DeltaAccumulator,
    buttons: u32,
    step: u8,
    /// The relative moves sent, added up until they are taken (`Gamepads::take_mouse_moves`).
    pub moved: (i32, i32),
}

impl Mouse {
    pub fn release(&mut self, queue: &mut InputQueue) {
        for (flag, button) in [
            (button::A, mouse_button::LEFT),
            (button::B, mouse_button::RIGHT),
        ] {
            if self.buttons & flag != 0 {
                let _ = queue.send_mouse_button(button, false);
            }
        }
        self.buttons = 0;
        self.start = None;
        self.last_tick = None;
        self.move_accum_x.reset();
        self.move_accum_y.reset();
        self.scroll_accum_v.reset();
        self.scroll_accum_h.reset();
    }

    /// Clears any in-progress Start-hold timer without releasing active mouse buttons.
    pub fn cancel_hold(&mut self) {
        self.start = None;
    }

    /// The stream menu's switch: flips the mouse whether or not holding Start does.
    pub fn toggle(&mut self, queue: &mut InputQueue) -> bool {
        self.release(queue);
        self.active = !self.active;
        self.from_menu = self.active;
        self.active
    }

    #[cfg(test)]
    pub(crate) fn backdate_start_for_test(&mut self, ago: Duration) {
        self.start = Some(Instant::now() - ago);
    }

    pub fn update(
        &mut self,
        report: Report,
        enabled: bool,
        precision: bool,
        now: Instant,
        queue: &mut InputQueue,
    ) -> Option<bool> {
        self.update_with_toggle(report, enabled, true, precision, now, queue)
    }

    pub fn update_with_toggle(
        &mut self,
        report: Report,
        enabled: bool,
        allow_toggle: bool,
        precision: bool,
        now: Instant,
        queue: &mut InputQueue,
    ) -> Option<bool> {
        let mut changed = None;
        if enabled {
            if allow_toggle {
                if report.buttons & button::PLAY != 0 {
                    self.start.get_or_insert(now);
                } else if self
                    .start
                    .take()
                    .is_some_and(|at| now.duration_since(at) >= Duration::from_millis(750))
                {
                    self.release(queue);
                    self.active = !self.active;
                    self.from_menu = false;
                    changed = Some(self.active);
                }
            } else {
                self.start = None;
            }
        } else if self.active && !self.from_menu {
            self.release(queue);
            self.active = false;
            changed = Some(false);
        }
        if !self.active {
            return changed;
        }
        let pressed = report.buttons & !self.buttons;
        let released = self.buttons & !report.buttons;
        for (flag, button) in [
            (button::A, mouse_button::LEFT),
            (button::B, mouse_button::RIGHT),
        ] {
            if (pressed | released) & flag != 0 {
                let _ = queue.send_mouse_button(button, pressed & flag != 0);
            }
        }
        if precision && pressed & button::Y != 0 {
            self.step = if self.step >= 128 {
                1
            } else {
                self.step.max(1) * 2
            };
        }
        if pressed & button::UP != 0 {
            let _ = queue.send_scroll(1);
        }
        if pressed & button::DOWN != 0 {
            let _ = queue.send_scroll(-1);
        }
        if pressed & button::LEFT != 0 {
            let _ = queue.send_hscroll(-1);
        }
        if pressed & button::RIGHT != 0 {
            let _ = queue.send_hscroll(1);
        }
        self.buttons = report.buttons;
        changed
    }

    /// Remaining time until the next 250 Hz controller-mouse tick, or `None` when inactive.
    pub fn next_tick_in(&self, now: Instant) -> Option<Duration> {
        if !self.active {
            return None;
        }
        Some(match self.last_tick {
            Some(at) => TICK_PERIOD.saturating_sub(now.saturating_duration_since(at)),
            None => Duration::ZERO,
        })
    }

    /// With `pointer` the stick moves this device's pointer and its position goes to the PC, else
    /// a relative move does.
    pub fn tick(
        &mut self,
        report: Report,
        rules: TickRules,
        mut pointer: Option<&mut StickPointer>,
        now: Instant,
        queue: &mut InputQueue,
    ) {
        if !self.active
            || self
                .last_tick
                .is_some_and(|at| now.saturating_duration_since(at) < TICK_PERIOD)
        {
            return;
        }
        let dt_scale = dt_compensation(self.last_tick, now);
        self.last_tick = Some(now);
        let scroll_stick = match rules.scrolling {
            AnalogScrolling::Right => ScrollStick::Right,
            AnalogScrolling::Left => ScrollStick::Left,
            AnalogScrolling::Off => ScrollStick::None,
        };
        let fixed_step = if rules.precision && self.buttons & button::X != 0 {
            i32::from(self.step.max(1))
        } else {
            0
        };
        let sensitivity = if rules.sensitivity_percent == 0 {
            100
        } else {
            rules.sensitivity_percent as i32
        };
        let plan = mouse_tick_step(
            report.ls.0,
            report.ls.1,
            report.rs.0,
            report.rs.1,
            scroll_stick,
            fixed_step,
            sensitivity,
            rules.lines,
        );
        for (x, y) in [
            plan.has_move1.then_some((plan.move1_x, plan.move1_y)),
            plan.has_move2.then_some((plan.move2_x, plan.move2_y)),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(pointer) = pointer.as_deref_mut() {
                if let Some(at) = pointer.step(x * dt_scale, y * dt_scale)
                    && queue.send_mouse_position(at.0, at.1, at.2, at.3).is_ok()
                {
                    pointer.note_sent(at);
                }
                continue;
            }
            let dx = self.move_accum_x.scale(x, dt_scale);
            let dy = self.move_accum_y.scale(y, dt_scale);
            if (dx != 0 || dy != 0) && queue.send_mouse_move(dx, dy).is_ok() {
                self.moved.0 = self.moved.0.saturating_add(i32::from(dx));
                self.moved.1 = self.moved.1.saturating_add(i32::from(dy));
            }
        }
        if plan.has_scroll {
            let sv = self.scroll_accum_v.scale(plan.scroll_v, dt_scale);
            let sh = self.scroll_accum_h.scale(plan.scroll_h, dt_scale);
            if sh != 0 {
                let _ = queue.send_high_res_hscroll(sh);
            }
            if sv != 0 {
                let _ = queue.send_high_res_scroll(sv);
            }
        }
    }
}

#[derive(Default)]
pub struct Touchpad {
    /// Sorted by `(touchpad, finger)` key, keeping index 0 as the lowest active contact without
    /// per-finger `BTreeMap` node heap allocations.
    contacts: Vec<((i32, i32), (f32, f32))>,
    remainder: (f32, f32),
    button: Option<u8>,
}

impl Touchpad {
    pub fn release(&mut self, queue: &mut InputQueue) {
        if let Some(button) = self.button.take() {
            let _ = queue.send_mouse_button(button, false);
        }
        self.contacts.clear();
        self.remainder = (0.0, 0.0);
    }

    pub fn button(&mut self, down: bool, queue: &mut InputQueue) {
        if down && self.button.is_none() {
            let button = if self.contacts.len() > 1 {
                mouse_button::RIGHT
            } else {
                mouse_button::LEFT
            };
            if queue.send_mouse_button(button, true).is_ok() {
                self.button = Some(button);
            }
        } else if !down && let Some(button) = self.button.take() {
            let _ = queue.send_mouse_button(button, false);
        }
    }

    pub fn touch(
        &mut self,
        event: &sdl3_sys::everything::SDL_GamepadTouchpadEvent,
        queue: &mut InputQueue,
    ) {
        use sdl3_sys::everything::*;
        let key = (event.touchpad, event.finger);
        if event.r#type == SDL_EVENT_GAMEPAD_TOUCHPAD_UP {
            if let Ok(pos) = self.contacts.binary_search_by_key(&key, |&(k, _)| k) {
                self.contacts.remove(pos);
            }
            self.remainder = (0.0, 0.0);
        } else if event.r#type == SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN {
            match self.contacts.binary_search_by_key(&key, |&(k, _)| k) {
                Ok(pos) => self.contacts[pos].1 = (event.x, event.y),
                Err(pos) => self.contacts.insert(pos, (key, (event.x, event.y))),
            }
            self.remainder = (0.0, 0.0);
        } else if let Some(pos) = self.contacts.iter().position(|&(k, _)| k == key) {
            let previous = &mut self.contacts[pos].1;
            let delta = (event.x - previous.0, event.y - previous.1);
            *previous = (event.x, event.y);
            if pos == 0 {
                let scrolling = self.contacts.len() > 1;
                let (x, y) = if scrolling {
                    (delta.0 * 720.0, -delta.1 * 720.0)
                } else {
                    (delta.0 * 1920.0, delta.1 * 1080.0)
                };
                let (x, y) = (x + self.remainder.0, y + self.remainder.1);
                self.remainder = (fract_f32(x), fract_f32(y));
                if scrolling {
                    if x.abs() >= 1.0 {
                        let _ = queue.send_high_res_hscroll(x as i16);
                    }
                    if y.abs() >= 1.0 {
                        let _ = queue.send_high_res_scroll(y as i16);
                    }
                } else if x.abs() >= 1.0 || y.abs() >= 1.0 {
                    let _ = queue.send_mouse_move(x as i16, y as i16);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use nightjar_core::input::packets::InputWire;
    use super::*;

    #[test]
    fn touchpad_scrolls_with_two_fingers_and_releases_the_original_click() {
        use nightjar_core::input::packets::magic;
        use sdl3_sys::everything::*;
        let mut touchpad = Touchpad::default();
        let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities {
            feature_flags: 1,
            app_version: [7, 1, 431, -1],
            ..Default::default()
        });
        let mut event = SDL_GamepadTouchpadEvent {
            r#type: SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN,
            x: 0.25,
            y: 0.25,
            ..Default::default()
        };
        touchpad.touch(&event, &mut queue);
        event.r#type = SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION;
        event.x = 0.5;
        touchpad.touch(&event, &mut queue);
        let mut packets = Vec::new();
        queue.drain(Instant::now(), false, &mut packets);
        assert!(packets.iter().any(|p| {
            p.data
                == nightjar_core::input::packets::InputEvent::MouseMove { dx: 480, dy: 0 }
                    .encode(true)
        }));
        event.r#type = SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN;
        event.finger = 1;
        touchpad.touch(&event, &mut queue);
        touchpad.button(true, &mut queue);
        event.finger = 0;
        event.r#type = SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION;
        event.y = 0.5;
        touchpad.touch(&event, &mut queue);
        event.finger = 1;
        event.r#type = SDL_EVENT_GAMEPAD_TOUCHPAD_UP;
        touchpad.touch(&event, &mut queue);
        touchpad.release(&mut queue);
        packets.clear();
        queue.drain(Instant::now(), false, &mut packets);
        assert!(
            packets
                .iter()
                .any(|p| u32::from_le_bytes(p.data[4..8].try_into().unwrap()) == magic::SCROLL)
        );
        assert_eq!(
            packets.last().unwrap().data,
            nightjar_core::input::packets::InputEvent::MouseButton {
                button: mouse_button::RIGHT,
                down: false
            }
            .encode(true)
        );
        assert!(touchpad.contacts.is_empty());
        assert!(touchpad.button.is_none());
    }

    #[test]
    fn hold_start_toggles_and_releasing_input_clears_mouse_buttons() {
        let mut mouse = Mouse::default();
        let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        let now = Instant::now();
        let held = Report {
            buttons: button::PLAY,
            ..Default::default()
        };
        mouse.update(held, true, true, now, &mut queue);
        assert_eq!(
            mouse.update(
                Report::default(),
                true,
                true,
                now + Duration::from_millis(749),
                &mut queue
            ),
            None
        );
        mouse.update(held, true, true, now, &mut queue);
        assert_eq!(
            mouse.update(
                Report::default(),
                true,
                true,
                now + Duration::from_millis(750),
                &mut queue
            ),
            Some(true)
        );
        mouse.update(
            Report {
                buttons: button::A | button::B | button::X | button::Y,
                ls: (32767, 0),
                ..Default::default()
            },
            true,
            true,
            now,
            &mut queue,
        );
        assert_eq!(mouse.step, 2);
        let before = queue.len();
        mouse.release(&mut queue);
        assert_eq!(queue.len(), before + 2);
        assert_eq!(mouse.buttons, 0);
        assert!(mouse.start.is_none());
        assert!(mouse.active);
        assert_eq!(
            mouse.update(Report::default(), false, true, now, &mut queue),
            Some(false)
        );
    }

    /// The stream menu's switch holds when holding Start is off in the settings (as in V+ PC);
    /// switching the setting off still ends a mouse that holding Start started.
    #[test]
    fn the_menu_switch_works_without_the_start_hold_setting() {
        let mut mouse = Mouse::default();
        let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        let now = Instant::now();
        assert!(mouse.toggle(&mut queue));
        assert_eq!(
            mouse.update(
                Report {
                    buttons: button::A,
                    ..Default::default()
                },
                false,
                false,
                now,
                &mut queue
            ),
            None
        );
        assert!(
            mouse.active,
            "a button press with the setting off keeps the menu's mouse"
        );
        assert_eq!(mouse.buttons, button::A, "and A clicks");
        assert!(!mouse.toggle(&mut queue));
        assert_eq!(mouse.buttons, 0, "switching off lets go of the buttons");

        let held = Report {
            buttons: button::PLAY,
            ..Default::default()
        };
        mouse.update(held, true, false, now, &mut queue);
        assert_eq!(
            mouse.update(
                Report::default(),
                true,
                false,
                now + Duration::from_millis(750),
                &mut queue
            ),
            Some(true)
        );
        assert_eq!(
            mouse.update(Report::default(), false, false, now, &mut queue),
            Some(false)
        );
    }

    #[test]
    fn stick_response_cadence_and_precision_steps_match_android() {
        let at = |sensitivity_percent, lines| TickRules {
            scrolling: AnalogScrolling::Right,
            precision: false,
            sensitivity_percent,
            lines,
        };
        fn decode_moves(queue: &mut InputQueue, now: Instant) -> Vec<(i16, i16)> {
            let mut packets = Vec::new();
            queue.drain(now, false, &mut packets);
            packets
                .into_iter()
                .filter_map(|p| {
                    let data = p.data;
                    let magic = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?);
                    if matches!(
                        magic,
                        nightjar_core::input::packets::magic::MOUSE_MOVE_REL
                            | nightjar_core::input::packets::magic::MOUSE_MOVE_REL_LEGACY
                    ) {
                        Some((
                            i16::from_be_bytes(data.get(8..10)?.try_into().ok()?),
                            i16::from_be_bytes(data.get(10..12)?.try_into().ok()?),
                        ))
                    } else {
                        None
                    }
                })
                .collect()
        }

        // 250 Hz (4 ms) ticks over 100 ms (25 ticks) preserve Android's exact total travel
        // across sensitivities (2x the 50 ms base curve).
        for (stick, sensitivity, expected_100ms) in [
            ((0, 0), 100, (0, 0)),
            ((16383, 0), 100, (16, 0)),
            ((32766, -32766), 100, (256, 256)),
            ((32766, -32766), 50, (128, 128)),
            ((32766, -32766), 200, (512, 512)),
            ((32766, -32766), 0, (256, 256)),
        ] {
            let mut mouse = Mouse {
                active: true,
                ..Default::default()
            };
            let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
            let base = Instant::now();
            let mut sum = (0i32, 0i32);
            for i in 0..25u64 {
                let t = base + Duration::from_millis(i * 4);
                mouse.tick(
                    Report {
                        ls: stick,
                        ..Default::default()
                    },
                    at(sensitivity, 0),
                    None,
                    t,
                    &mut queue,
                );
                for (dx, dy) in decode_moves(&mut queue, t + Duration::from_millis(2)) {
                    sum.0 += i32::from(dx);
                    sum.1 += i32::from(dy);
                }
            }
            assert_eq!(
                sum, expected_100ms,
                "stick={stick:?} sensitivity={sensitivity}"
            );
        }

        // Small deflection accumulates sub-pixel remainders across 4 ms ticks instead of stalling at 0.
        let mut slow = Mouse {
            active: true,
            ..Default::default()
        };
        let mut slow_q = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        let base = Instant::now();
        let mut slow_total = 0i32;
        for i in 0..50u64 {
            let t = base + Duration::from_millis(i * 4);
            slow.tick(
                Report {
                    ls: (7000, 0),
                    ..Default::default()
                },
                at(100, 0),
                None,
                t,
                &mut slow_q,
            );
            for (dx, _) in decode_moves(&mut slow_q, t + Duration::from_millis(2)) {
                slow_total += i32::from(dx);
            }
        }
        assert!(
            slow_total > 0,
            "sub-pixel accumulation must emit movement on gentle deflection"
        );

        // Precision steps cycle 2..128..1 and 250 Hz cadence skips 3 ms and fires at 4 ms.
        let mut mouse = Mouse {
            active: true,
            ..Default::default()
        };
        let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        let now = Instant::now();
        assert_eq!(mouse.next_tick_in(now), Some(Duration::ZERO));
        for expected in [2, 4, 8, 16, 32, 64, 128, 1, 2] {
            mouse.update(
                Report {
                    buttons: button::Y,
                    ..Default::default()
                },
                true,
                true,
                now,
                &mut queue,
            );
            assert_eq!(mouse.step, expected);
            mouse.update(Report::default(), true, true, now, &mut queue);
        }
        mouse.tick(
            Report {
                ls: (32766, 0),
                ..Default::default()
            },
            at(100, 0),
            None,
            now,
            &mut queue,
        );
        assert_eq!(
            mouse.next_tick_in(now + Duration::from_millis(1)),
            Some(Duration::from_millis(3))
        );
        let queued = queue.len();
        mouse.tick(
            Report {
                ls: (32766, 0),
                ..Default::default()
            },
            at(100, 0),
            None,
            now + Duration::from_millis(3),
            &mut queue,
        );
        assert_eq!(queue.len(), queued, "must not fire before 4 ms period");
        let after_4 = now + Duration::from_millis(4);
        mouse.tick(
            Report {
                ls: (32766, 0),
                ..Default::default()
            },
            at(100, 0),
            None,
            after_4,
            &mut queue,
        );
        assert!(
            queue.len() > queued
                || !decode_moves(&mut queue, after_4 + Duration::from_millis(2)).is_empty()
        );

        // Late ticks (e.g. 8 ms) apply dt compensation so travel speed stays constant.
        let mut dt_mouse = Mouse {
            active: true,
            ..Default::default()
        };
        let mut dt_q = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        dt_mouse.tick(
            Report {
                ls: (32766, 0),
                ..Default::default()
            },
            at(100, 0),
            None,
            now,
            &mut dt_q,
        );
        let first = decode_moves(&mut dt_q, now + Duration::from_millis(2));
        dt_mouse.tick(
            Report {
                ls: (32766, 0),
                ..Default::default()
            },
            at(100, 0),
            None,
            now + Duration::from_millis(8),
            &mut dt_q,
        );
        let doubled = decode_moves(&mut dt_q, now + Duration::from_millis(10));
        assert!((i32::from(doubled[0].0) - i32::from(first[0].0) * 2).abs() <= 1);

        // A -0.5 remainder on a stationary axis must not oscillate -1/+1 on subsequent zero deltas.
        let mut accum = DeltaAccumulator { remainder: -0.5 };
        for _ in 0..8 {
            assert_eq!(accum.scale(0.0, 1.0), 0);
        }
        assert_eq!(accum.scale(0.5, 1.0), 0);
    }

    #[test]
    fn unfocused_start_hold_does_not_toggle_or_disable_active_mouse() {
        let mut mouse = Mouse::default();
        let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        let now = Instant::now();
        let start_held = Report {
            buttons: button::PLAY,
            ..Default::default()
        };
        // Holding Start while unfocused (`allow_toggle = false`) never turns mouse mode on.
        assert_eq!(
            mouse.update_with_toggle(start_held, true, false, false, now, &mut queue),
            None
        );
        assert_eq!(
            mouse.update_with_toggle(
                Report::default(),
                true,
                false,
                false,
                now + Duration::from_millis(900),
                &mut queue
            ),
            None
        );
        assert!(!mouse.active);

        // Losing focus mid-hold cancels the pending hold so refocusing and releasing does not fire.
        mouse.update_with_toggle(start_held, true, true, false, now, &mut queue);
        mouse.cancel_hold();
        assert_eq!(
            mouse.update_with_toggle(
                Report::default(),
                true,
                true,
                false,
                now + Duration::from_millis(900),
                &mut queue
            ),
            None
        );
        assert!(!mouse.active);

        // Once active while focused, losing focus does not turn off Start-activated mouse mode
        // or allow an unfocused Start hold to flip it off.
        mouse.update_with_toggle(start_held, true, true, false, now, &mut queue);
        assert_eq!(
            mouse.update_with_toggle(
                Report::default(),
                true,
                true,
                false,
                now + Duration::from_millis(800),
                &mut queue
            ),
            Some(true)
        );
        assert!(mouse.active);
        assert_eq!(
            mouse.update_with_toggle(
                start_held,
                true,
                false,
                false,
                now + Duration::from_millis(900),
                &mut queue
            ),
            None
        );
        assert_eq!(
            mouse.update_with_toggle(
                Report::default(),
                true,
                false,
                false,
                now + Duration::from_millis(1800),
                &mut queue
            ),
            None
        );
        assert!(mouse.active);
    }
}
