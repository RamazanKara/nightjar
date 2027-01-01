//! Touch and stylus/pen event tracking and Moonlight input packet translation.

use nightjar_core::input::{InputQueue, packets::touch_event};
use rubylight_protocol::pen::ROLL_UNKNOWN;
use sdl3_sys::everything::*;

/// Flat contact map (at most 32 simultaneous touches) with O(1) lowest-free-ID allocation via
/// bitmask and zero hashing.
#[derive(Default)]
struct ContactMap {
    entries: Vec<((u64, u64), u32)>,
    used_mask: u32,
}

impl ContactMap {
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.used_mask = 0;
    }

    fn get(&self, key: &(u64, u64)) -> Option<u32> {
        self.entries
            .iter()
            .find_map(|&(k, id)| (k == *key).then_some(id))
    }

    fn contains_key(&self, key: &(u64, u64)) -> bool {
        self.get(key).is_some()
    }

    fn insert(&mut self, key: (u64, u64), id: u32) {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            self.used_mask &= !(1u32 << *existing);
            *existing = id;
        } else {
            self.entries.push((key, id));
        }
        self.used_mask |= 1u32 << id;
    }

    fn remove(&mut self, key: &(u64, u64)) {
        if let Some(pos) = self.entries.iter().position(|&(k, _)| k == *key) {
            let (_, id) = self.entries.swap_remove(pos);
            self.used_mask &= !(1u32 << id);
        }
    }
}

#[cfg(test)]
impl std::ops::Index<&(u64, u64)> for ContactMap {
    type Output = u32;

    fn index(&self, key: &(u64, u64)) -> &u32 {
        self.entries
            .iter()
            .find_map(|(k, id)| (k == key).then_some(id))
            .expect("contact key present")
    }
}

#[derive(Default)]
pub struct Touch {
    contacts: ContactMap,
    /// Finger UP/CANCEL packets refused by a full input queue, keeping their slot reserved until sent.
    pending_ends: Vec<(u8, u32, f32, f32, f32)>,
    /// A `CANCEL_ALL` from [`Self::release`] was refused by a full input queue; keep all active
    /// contacts and occupied IDs intact and retry `CANCEL_ALL` before admitting any new finger
    /// events so remote held contact IDs are never reused.
    pending_cancel_all: bool,
    pen: Option<Pen>,
    /// The next finger event's contact across, in window points, where the device says (iPhone Duo).
    contact: Option<f32>,
    /// Three- and four-finger taps (`stream::finger_taps`).
    pub(super) taps: nightjar_policy::finger_taps::FingerTaps,
}

struct Pen {
    id: SDL_PenID,
    position: (f32, f32),
    state: SDL_PenInputFlags,
    pressure: f32,
    distance: f32,
    tilt: [Option<f32>; 2],
    /// Cached Moonlight `(rotation, tilt)` derived from `tilt` and refreshed only on tilt axis
    /// updates so high-rate pen motion/pressure events skip 5 libm trig calls per event.
    cached_tilt: (u16, u8),
    /// Barrel roll, degrees 0-359 clockwise, or `ROLL_UNKNOWN`.
    roll: u16,
    sent: bool,
    down: bool,
    pending_up: bool,
}

/// SDL's x and y tilt as Moonlight's tilt direction (degrees clockwise, the host's inverse of
/// it gives the x and y tilt back) and tilt from upright; both unknown without both axes.
fn tilt(tilt: [Option<f32>; 2]) -> (u16, u8) {
    let [Some(x), Some(y)] = tilt else {
        return (u16::MAX, u8::MAX);
    };
    let (x, y) = (x.to_radians().tan(), y.to_radians().tan());
    let rotation = (-x).atan2(y).to_degrees().rem_euclid(360.0).round() as u16 % 360;
    (
        rotation,
        x.hypot(y).atan().to_degrees().round().clamp(0.0, 90.0) as u8,
    )
}

pub(super) fn position(x: f32, y: f32, rect: SDL_FRect, clamp: bool) -> Option<(f32, f32)> {
    if !x.is_finite() || !y.is_finite() || rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let (x, y) = ((x - rect.x) / rect.w, (y - rect.y) / rect.h);
    if !clamp && (!(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y)) {
        return None;
    }
    Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
}

impl Pen {
    fn new(id: SDL_PenID) -> Self {
        Self {
            id,
            position: (0.0, 0.0),
            state: SDL_PenInputFlags(0),
            pressure: 0.0,
            distance: 0.0,
            tilt: [None, None],
            cached_tilt: (u16::MAX, u8::MAX),
            roll: ROLL_UNKNOWN,
            sent: false,
            down: false,
            pending_up: false,
        }
    }

    fn send(&mut self, event: u8, queue: &mut InputQueue) -> bool {
        let tool = if self.state & SDL_PEN_INPUT_ERASER_TIP != SDL_PenInputFlags(0) {
            2
        } else {
            1
        };
        let buttons = ((self.state.0 >> 1) & 7) as u8;
        let (rotation, tilt) = self.cached_tilt;
        let ok = queue
            .send_pen(
                event,
                tool,
                buttons,
                self.position.0,
                self.position.1,
                // The press itself already has one (SDL reports the pressure first).
                if self.down || event == touch_event::DOWN {
                    self.pressure
                } else {
                    self.distance
                },
                0.0,
                0.0,
                rotation,
                tilt,
                self.roll,
            )
            .is_ok();
        if ok {
            self.sent = true;
            if matches!(
                event,
                touch_event::UP | touch_event::CANCEL | touch_event::HOVER_LEAVE
            ) {
                self.down = false;
                self.pending_up = false;
            }
        }
        ok
    }
}

impl Touch {
    /// What the next finger events' contact measures, in window points; `None` while not known.
    pub fn set_contact(&mut self, across: Option<f32>) {
        self.contact = across.filter(|a| a.is_finite() && *a > 0.0);
    }

    fn flush_pending_cancel_all(&mut self, queue: &mut InputQueue) {
        if !self.pending_cancel_all {
            return;
        }
        if queue
            .send_touch(
                touch_event::CANCEL_ALL,
                0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                u16::MAX,
            )
            .is_ok()
        {
            self.contacts.clear();
            self.pending_ends.clear();
            self.pending_cancel_all = false;
        }
    }

    fn flush_pending_ends(&mut self, queue: &mut InputQueue) {
        self.flush_pending_cancel_all(queue);
        if !self.pending_cancel_all {
            let mut i = 0;
            while i < self.pending_ends.len() {
                let (action, id, x, y, pressure) = self.pending_ends[i];
                if queue
                    .send_touch(action, id, x, y, pressure, 0.0, 0.0, u16::MAX)
                    .is_ok()
                {
                    self.pending_ends.swap_remove(i);
                } else {
                    i += 1;
                }
            }
        }
        if let Some(pen) = self.pen.as_mut()
            && pen.pending_up
        {
            let _ = pen.send(touch_event::UP, queue);
        }
    }

    pub(super) fn release_fingers(&mut self, queue: &mut InputQueue) {
        self.taps.forget();
        self.flush_pending_ends(queue);
        if !self.pending_cancel_all && (!self.contacts.is_empty() || !self.pending_ends.is_empty())
        {
            self.pending_cancel_all = true;
            self.flush_pending_cancel_all(queue);
        }
    }

    pub fn release(&mut self, queue: &mut InputQueue) {
        self.release_fingers(queue);
        if let Some(mut pen) = self.pen.take()
            && (pen.sent || pen.down)
        {
            pen.state = SDL_PenInputFlags(0);
            let _ = pen.send(touch_event::CANCEL, queue);
            let _ = pen.send(touch_event::HOVER_LEAVE, queue);
        }
    }

    pub fn handle(
        &mut self,
        event: &SDL_Event,
        rect: SDL_FRect,
        area: (i32, i32),
        density: f32,
        queue: &mut InputQueue,
    ) {
        self.flush_pending_ends(queue);
        // SAFETY: each union member is selected by its SDL event type.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            if matches!(
                kind,
                SDL_EVENT_FINGER_DOWN
                    | SDL_EVENT_FINGER_MOTION
                    | SDL_EVENT_FINGER_UP
                    | SDL_EVENT_FINGER_CANCELED
            ) {
                if self.pending_cancel_all {
                    return;
                }
                let finger = event.tfinger;
                let key = (finger.touchID.0, finger.fingerID.0);
                let down = kind == SDL_EVENT_FINGER_DOWN;
                let Some((x, y)) = position(
                    finger.x * area.0 as f32,
                    finger.y * area.1 as f32,
                    rect,
                    !down,
                ) else {
                    return;
                };
                let id = if down {
                    if self.contacts.contains_key(&key) {
                        return;
                    }
                    let mut occupied = self.contacts.used_mask;
                    for &(_, pending_id, ..) in &self.pending_ends {
                        if pending_id < 32 {
                            occupied |= 1u32 << pending_id;
                        }
                    }
                    let free = (!occupied).trailing_zeros();
                    if free >= 32 {
                        return;
                    }
                    free
                } else {
                    let Some(id) = self.contacts.get(&key) else {
                        return;
                    };
                    id
                };
                let action = match kind {
                    SDL_EVENT_FINGER_DOWN => touch_event::DOWN,
                    SDL_EVENT_FINGER_UP => touch_event::UP,
                    SDL_EVENT_FINGER_CANCELED => touch_event::CANCEL,
                    _ => touch_event::MOVE,
                };
                let pressure = finger.pressure.clamp(0.0, 1.0);
                // A round contact: its size on the wire is a part of the picture's width and height,
                // and turned by 0 degrees the host takes one for each.
                let (major, minor, rotation) =
                    self.contact.map_or((0.0, 0.0, u16::MAX), |across| {
                        let across = across * density;
                        ((across / rect.w).min(1.0), (across / rect.h).min(1.0), 0)
                    });
                if queue
                    .send_touch(action, id, x, y, pressure, major, minor, rotation)
                    .is_ok()
                {
                    if down {
                        self.contacts.insert(key, id);
                    } else if matches!(action, touch_event::UP | touch_event::CANCEL) {
                        self.contacts.remove(&key);
                    }
                } else if matches!(action, touch_event::UP | touch_event::CANCEL) {
                    self.contacts.remove(&key);
                    self.pending_ends.push((action, id, x, y, pressure));
                }
                return;
            }
            if kind == SDL_EVENT_PEN_PROXIMITY_OUT {
                if self
                    .pen
                    .as_ref()
                    .is_some_and(|p| p.id == event.pproximity.which)
                    && let Some(mut pen) = self.pen.take()
                {
                    pen.state = SDL_PenInputFlags(0);
                    if pen.sent || pen.down {
                        if pen.down || pen.pending_up {
                            let _ = pen.send(touch_event::CANCEL, queue);
                        }
                        let _ = pen.send(touch_event::HOVER_LEAVE, queue);
                    }
                }
                return;
            }
            let (id, state, x, y) = match kind {
                SDL_EVENT_PEN_MOTION => {
                    let e = event.pmotion;
                    (e.which, e.pen_state, e.x, e.y)
                }
                SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                    let e = event.ptouch;
                    (e.which, e.pen_state, e.x, e.y)
                }
                SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                    let e = event.pbutton;
                    (e.which, e.pen_state, e.x, e.y)
                }
                SDL_EVENT_PEN_AXIS => {
                    let e = event.paxis;
                    (e.which, e.pen_state, e.x, e.y)
                }
                _ => return,
            };
            let pen = self.pen.get_or_insert_with(|| Pen::new(id));
            // The wire carries one pen; a second tablet must not release the first pen's stroke.
            if pen.id != id {
                return;
            }
            if kind == SDL_EVENT_PEN_AXIS && event.paxis.value.is_finite() {
                let value = event.paxis.value;
                match event.paxis.axis {
                    SDL_PEN_AXIS_PRESSURE => pen.pressure = value.clamp(0.0, 1.0),
                    SDL_PEN_AXIS_DISTANCE => pen.distance = value.clamp(0.0, 1.0),
                    SDL_PEN_AXIS_XTILT => {
                        pen.tilt[0] = Some(value.clamp(-90.0, 90.0));
                        pen.cached_tilt = tilt(pen.tilt);
                    }
                    SDL_PEN_AXIS_YTILT => {
                        pen.tilt[1] = Some(value.clamp(-90.0, 90.0));
                        pen.cached_tilt = tilt(pen.tilt);
                    }
                    // SDL's rotation is the barrel roll, -180 to 180 clockwise from up.
                    SDL_PEN_AXIS_ROTATION => {
                        pen.roll = value.rem_euclid(360.0).round() as u16 % 360
                    }
                    _ => return,
                }
            }
            let Some(position) = position(x * density, y * density, rect, pen.down) else {
                if pen.sent && pen.send(touch_event::HOVER_LEAVE, queue) {
                    pen.sent = false;
                }
                return;
            };
            pen.position = position;
            pen.state = state;
            let action = match kind {
                SDL_EVENT_PEN_DOWN => {
                    pen.pending_up = false;
                    if pen.send(touch_event::DOWN, queue) {
                        pen.down = true;
                    }
                    return;
                }
                SDL_EVENT_PEN_UP if pen.down => {
                    if !pen.send(touch_event::UP, queue) {
                        pen.pending_up = true;
                    }
                    return;
                }
                SDL_EVENT_PEN_UP => return,
                SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => touch_event::BUTTON_ONLY,
                _ if pen.down => touch_event::MOVE,
                _ if state & SDL_PEN_INPUT_DOWN != SDL_PenInputFlags(0) => return,
                _ => touch_event::HOVER,
            };
            let _ = pen.send(action, queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::present::letterbox;
    use super::*;
    use nightjar_core::control::HostCapabilities;

    #[test]
    fn touch_coordinates_follow_cropping_stretching_and_top_alignment() {
        use crate::config::VideoScaling::*;
        for mode in [Fit, Fill, Stretch, Native] {
            let rect = super::super::present::viewport((1920, 1080), (1280, 1024), mode, false);
            assert_eq!(position(640.0, 512.0, rect, false), Some((0.5, 0.5)));
        }
        let rect = super::super::present::viewport((1920, 1080), (1280, 1024), Native, true);
        assert_eq!(position(0.0, 0.0, rect, false), Some((1.0 / 6.0, 0.0)));
        let rect = super::super::present::viewport((1920, 1080), (1280, 1024), Fit, true);
        assert_eq!(position(640.0, 0.0, rect, false), Some((0.5, 0.0)));
        assert_eq!(position(640.0, 900.0, rect, false), None);
        assert_eq!(position(640.0, 900.0, rect, true), Some((0.5, 1.0)));
    }

    #[test]
    fn contacts_respect_bars_and_device_ids_and_cancel_on_release() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        let mut event = SDL_TouchFingerEvent {
            r#type: SDL_EVENT_FINGER_DOWN,
            touchID: SDL_TouchID(1),
            fingerID: SDL_FingerID(3),
            x: 0.5,
            y: 0.0,
            pressure: 0.4,
            ..Default::default()
        };
        touch.handle(
            &SDL_Event { tfinger: event },
            letterbox((1920, 1080), (2560, 1600)),
            (2560, 1600),
            2.0,
            &mut q,
        );
        assert!(touch.contacts.is_empty());
        event.y = 0.5;
        for device in [1, 2] {
            event.touchID = SDL_TouchID(device);
            touch.handle(
                &SDL_Event { tfinger: event },
                letterbox((1920, 1080), (2560, 1600)),
                (2560, 1600),
                2.0,
                &mut q,
            );
        }
        assert_eq!(touch.contacts.len(), 2);
        assert_ne!(touch.contacts[&(1, 3)], touch.contacts[&(2, 3)]);
        touch.release(&mut q);
        assert!(touch.contacts.is_empty());
        let mut packets = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut packets);
        assert_eq!(packets.last().unwrap().data[8], touch_event::CANCEL_ALL);
        assert_eq!(
            position(1280.0, 800.0, letterbox((1920, 1080), (2560, 1600)), false),
            Some((0.5, 0.5))
        );
        assert_eq!(
            position(f32::NAN, 0.0, letterbox((1920, 1080), (2560, 1600)), true),
            None
        );
    }

    /// A finger's size goes as a part of the picture, per axis, so a round contact stays round on
    /// the PC; without one the packet says unknown, as before.
    #[test]
    fn a_known_finger_size_goes_with_the_touch() {
        let packet = |contact: Option<f32>| {
            let mut touch = Touch::default();
            touch.set_contact(contact);
            let mut q = InputQueue::new(&HostCapabilities {
                feature_flags: 1,
                ..Default::default()
            });
            let event = SDL_TouchFingerEvent {
                r#type: SDL_EVENT_FINGER_DOWN,
                touchID: SDL_TouchID(1),
                fingerID: SDL_FingerID(3),
                x: 0.5,
                y: 0.5,
                ..Default::default()
            };
            touch.handle(
                &SDL_Event { tfinger: event },
                letterbox((2000, 1000), (2000, 1000)),
                (2000, 1000),
                2.0,
                &mut q,
            );
            let mut packets = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut packets);
            packets.pop().unwrap().data
        };
        let has =
            |data: &[u8], value: f32| data.windows(4).any(|bytes| bytes == value.to_le_bytes());
        // 40 points at density 2 are 80 pixels: 0.04 of 2000 and 0.08 of 1000.
        let known = packet(Some(40.0));
        assert!(has(&known, 0.04) && has(&known, 0.08), "{known:?}");
        let unknown = packet(None);
        assert!(
            !has(&unknown, 0.04)
                && unknown
                    .windows(2)
                    .any(|bytes| bytes == u16::MAX.to_le_bytes())
        );
        assert_eq!(packet(Some(f32::NAN)), unknown);
    }

    #[test]
    fn pen_release_clears_buttons_and_ends_stroke() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        let event = SDL_PenTouchEvent {
            r#type: SDL_EVENT_PEN_DOWN,
            which: SDL_PenID(7),
            x: 50.0,
            y: 50.0,
            pen_state: SDL_PEN_INPUT_DOWN | SDL_PEN_INPUT_BUTTON_1 | SDL_PEN_INPUT_ERASER_TIP,
            down: true,
            ..Default::default()
        };
        touch.handle(
            &SDL_Event { ptouch: event },
            letterbox((100, 100), (100, 100)),
            (100, 100),
            1.0,
            &mut q,
        );
        assert!(touch.pen.as_ref().unwrap().down);
        touch.release(&mut q);
        let mut packets = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut packets);
        assert_eq!(packets[packets.len() - 2].data[8], touch_event::CANCEL);
        assert_eq!(packets.last().unwrap().data[8], touch_event::HOVER_LEAVE);
        assert!(touch.pen.is_none());
    }

    /// SDL reports a press's pressure before the press: it goes with it, not the hover distance.
    #[test]
    fn a_pen_press_carries_its_pressure() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        for (axis, value) in [(SDL_PEN_AXIS_DISTANCE, 0.2), (SDL_PEN_AXIS_PRESSURE, 0.8)] {
            let paxis = SDL_PenAxisEvent {
                r#type: SDL_EVENT_PEN_AXIS,
                which: SDL_PenID(1),
                x: 50.0,
                y: 50.0,
                axis,
                value,
                ..Default::default()
            };
            let rect = letterbox((100, 100), (100, 100));
            touch.handle(&SDL_Event { paxis }, rect, (100, 100), 1.0, &mut q);
        }
        let ptouch = SDL_PenTouchEvent {
            r#type: SDL_EVENT_PEN_DOWN,
            which: SDL_PenID(1),
            x: 50.0,
            y: 50.0,
            pen_state: SDL_PEN_INPUT_DOWN,
            down: true,
            ..Default::default()
        };
        let rect = letterbox((100, 100), (100, 100));
        touch.handle(&SDL_Event { ptouch }, rect, (100, 100), 1.0, &mut q);
        let mut packets = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut packets);
        let down = &packets.last().unwrap().data;
        assert_eq!(down[8], touch_event::DOWN);
        assert_eq!(down[20..24], 0.8f32.to_le_bytes());
    }

    /// SDL's rotation axis is the barrel roll: it goes as 0x5500000B to a host that takes it
    /// and is never sent as the tilt's direction, which comes from the x and y tilt.
    #[test]
    fn pen_rotation_is_the_barrel_roll_and_tilt_keeps_its_direction() {
        let packet = |offered: bool| {
            let mut touch = Touch::default();
            let mut q = InputQueue::new(&HostCapabilities {
                feature_flags: 1,
                ..Default::default()
            });
            q.set_pen_barrel_roll(offered);
            for (axis, value) in [
                (SDL_PEN_AXIS_XTILT, 20.0),
                (SDL_PEN_AXIS_YTILT, -10.0),
                (SDL_PEN_AXIS_ROTATION, -90.0),
            ] {
                let event = SDL_PenAxisEvent {
                    r#type: SDL_EVENT_PEN_AXIS,
                    which: SDL_PenID(7),
                    x: 50.0,
                    y: 50.0,
                    axis,
                    value,
                    ..Default::default()
                };
                touch.handle(
                    &SDL_Event { paxis: event },
                    letterbox((100, 100), (100, 100)),
                    (100, 100),
                    1.0,
                    &mut q,
                );
            }
            let mut packets = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut packets);
            packets.pop().unwrap().data
        };
        let stock = packet(false);
        assert_eq!(stock.len(), 36);
        let rolled = packet(true);
        let rolled = rubylight_protocol::pen::PenBarrelRoll::decode(&rolled).expect("0x5500000B");
        assert_eq!(rolled.roll(), 270);
        assert_eq!(rolled.pen()[..], stock[..]);
        // The host turns the direction and tilt back into Windows' x and y tilt.
        let rotation = f32::from(u16::from_le_bytes([stock[24], stock[25]])).to_radians();
        let angle = f32::from(stock[26]).to_radians();
        let x = ((-rotation).sin() * angle.sin())
            .atan2(angle.cos())
            .to_degrees();
        let y = ((-rotation).cos() * angle.sin())
            .atan2(angle.cos())
            .to_degrees();
        assert!(
            (x.to_radians().tan() / y.to_radians().tan()
                - 20f32.to_radians().tan() / -10f32.to_radians().tan())
            .abs()
                < 0.05,
            "{x} {y}"
        );
        assert!(x > 0.0 && y < 0.0, "{x} {y}");
        assert_eq!(
            tilt(super::Pen::new(SDL_PenID(1)).tilt),
            (u16::MAX, u8::MAX)
        );
    }

    #[test]
    fn refused_up_on_full_queue_retries_and_keeps_pen_state() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        let full = |q: &mut InputQueue| {
            let mut n = 0;
            while q.send_mouse_button(1, true).is_ok() {
                n += 1;
            }
            while q.send_mouse_button(1, false).is_ok() {
                n += 1;
            }
            n
        };
        let drain_all = |q: &mut InputQueue| {
            let mut out = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut out);
            out
        };
        let area = (100, 100);
        let rect = letterbox(area, area);
        // Finger down -> full queue -> finger up refused -> drained -> next event flushes UP.
        let down = SDL_TouchFingerEvent {
            r#type: SDL_EVENT_FINGER_DOWN,
            touchID: SDL_TouchID(1),
            fingerID: SDL_FingerID(2),
            x: 0.5,
            y: 0.5,
            pressure: 0.5,
            ..Default::default()
        };
        touch.handle(&SDL_Event { tfinger: down }, rect, area, 1.0, &mut q);
        let _ = full(&mut q);
        let up = SDL_TouchFingerEvent {
            r#type: SDL_EVENT_FINGER_UP,
            ..down
        };
        touch.handle(&SDL_Event { tfinger: up }, rect, area, 1.0, &mut q);
        assert_eq!(touch.pending_ends.len(), 1);
        let _ = drain_all(&mut q);
        touch.release(&mut q);
        let packets = drain_all(&mut q);
        assert!(
            packets
                .iter()
                .any(|p| p.data.get(8) == Some(&touch_event::UP))
        );

        // Pen down -> full queue -> pen UP refused keeps `down == true` -> drained -> flushed.
        let pen_down = SDL_PenTouchEvent {
            r#type: SDL_EVENT_PEN_DOWN,
            which: SDL_PenID(3),
            x: 50.0,
            y: 50.0,
            pen_state: SDL_PEN_INPUT_DOWN,
            down: true,
            ..Default::default()
        };
        touch.handle(&SDL_Event { ptouch: pen_down }, rect, area, 1.0, &mut q);
        assert!(touch.pen.as_ref().unwrap().down);
        let _ = full(&mut q);
        let pen_up = SDL_PenTouchEvent {
            r#type: SDL_EVENT_PEN_UP,
            which: SDL_PenID(3),
            x: 50.0,
            y: 50.0,
            pen_state: SDL_PenInputFlags(0),
            down: false,
            ..Default::default()
        };
        touch.handle(&SDL_Event { ptouch: pen_up }, rect, area, 1.0, &mut q);
        assert!(
            touch.pen.as_ref().unwrap().down,
            "refused UP must not mark pen up before host gets it"
        );
        assert!(touch.pen.as_ref().unwrap().pending_up);
        let _ = drain_all(&mut q);
        touch.handle(
            &SDL_Event {
                ptouch: SDL_PenTouchEvent {
                    r#type: SDL_EVENT_PEN_UP,
                    ..pen_up
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        assert!(!touch.pen.as_ref().unwrap().down);
        let packets = drain_all(&mut q);
        assert!(
            packets
                .iter()
                .any(|p| p.data.get(8) == Some(&touch_event::UP))
        );
    }

    #[test]
    fn failed_cancel_all_preserves_contact_ids_and_retries_before_new_touches() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        let fill_including_reserve = |q: &mut InputQueue| {
            while q.send_mouse_button(1, true).is_ok() {}
            while q.send_mouse_button(1, false).is_ok() {}
        };
        let drain_all = |q: &mut InputQueue| {
            let mut out = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut out);
            out
        };
        let area = (100, 100);
        let rect = letterbox(area, area);

        // Put two fingers down on the host (allocating contact IDs 0 and 1).
        let finger = |finger_id: u64, kind: SDL_EventType| SDL_TouchFingerEvent {
            r#type: kind,
            touchID: SDL_TouchID(1),
            fingerID: SDL_FingerID(finger_id),
            x: 0.5,
            y: 0.5,
            pressure: 0.5,
            ..Default::default()
        };
        touch.handle(
            &SDL_Event {
                tfinger: finger(1, SDL_EVENT_FINGER_DOWN),
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.handle(
            &SDL_Event {
                tfinger: finger(2, SDL_EVENT_FINGER_DOWN),
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        assert_eq!(touch.contacts.len(), 2);
        assert_eq!(touch.contacts.used_mask, 0b11);
        let _ = drain_all(&mut q);

        // Fill both main queue and release reserve so `CANCEL_ALL` fails.
        fill_including_reserve(&mut q);
        touch.release(&mut q);
        assert!(
            touch.pending_cancel_all,
            "failed CANCEL_ALL must latch pending_cancel_all"
        );
        assert_eq!(
            touch.contacts.len(),
            2,
            "contacts held remotely must stay reserved until CANCEL_ALL succeeds"
        );
        assert_eq!(touch.contacts.used_mask, 0b11);

        // While the queue is still full, a new finger DOWN must not reuse IDs 0/1 or clear state.
        touch.handle(
            &SDL_Event {
                tfinger: finger(3, SDL_EVENT_FINGER_DOWN),
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        assert!(touch.pending_cancel_all);
        assert_eq!(touch.contacts.len(), 2);
        assert_eq!(touch.contacts.used_mask, 0b11);
        assert!(!touch.contacts.contains_key(&(1, 3)));

        // Once the queue drains, the next finger DOWN retries CANCEL_ALL first, clears the old
        // contacts, and only then sends the new contact DOWN in causal order.
        let _ = drain_all(&mut q);
        touch.handle(
            &SDL_Event {
                tfinger: finger(3, SDL_EVENT_FINGER_DOWN),
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        assert!(!touch.pending_cancel_all);
        assert_eq!(touch.contacts.len(), 1);
        assert_eq!(touch.contacts[&(1, 3)], 0);
        let packets = drain_all(&mut q);
        let touch_events: Vec<u8> = packets
            .iter()
            .filter_map(|p| p.data.get(8).copied())
            .collect();
        assert_eq!(
            touch_events,
            vec![touch_event::CANCEL_ALL, touch_event::DOWN],
            "CANCEL_ALL must reach the host strictly before reusing a contact ID"
        );

        // Also verify a subsequent `release()` retries a latched `CANCEL_ALL` exactly once.
        fill_including_reserve(&mut q);
        touch.release(&mut q);
        assert!(touch.pending_cancel_all);
        assert_eq!(touch.contacts.len(), 1);
        let _ = drain_all(&mut q);
        touch.release(&mut q);
        assert!(!touch.pending_cancel_all);
        assert!(touch.contacts.is_empty());
        assert_eq!(touch.contacts.used_mask, 0);
        let packets = drain_all(&mut q);
        let cancel_count = packets
            .iter()
            .filter(|p| p.data.get(8) == Some(&touch_event::CANCEL_ALL))
            .count();
        assert_eq!(cancel_count, 1, "retried release must emit CANCEL_ALL once");
    }
}
