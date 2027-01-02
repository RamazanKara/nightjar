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

#[derive(Clone, Copy)]
struct PendingPen {
    action: u8,
    timestamp: u64,
    position: (f32, f32),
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
    in_proximity: bool,
    sent: bool,
    /// Where the PC last saw the pen in range, until it lifts or leaves.
    seen: Option<(f32, f32)>,
    down: bool,
    pending_up: bool,
    /// Pending batchable pen sample (`HOVER` or `MOVE`), flushed once all axis events of the
    /// sample have been applied so the PC gets one complete packet per sample.
    pending: Option<PendingPen>,
}

/// SDL's x and y tilt as Moonlight's tilt direction (degrees clockwise, the host's inverse of
/// it gives the x and y tilt back) and tilt from upright; both unknown without both axes.
fn tilt(tilt: [Option<f32>; 2]) -> (u16, u8) {
    let [Some(x), Some(y)] = tilt else {
        return (u16::MAX, u8::MAX);
    };
    let tan_deg = |deg: f32| {
        let rad = f64::from(deg.clamp(-90.0, 90.0)).to_radians();
        let cos = rad.cos().max(0.0);
        if cos == 0.0 {
            rad.sin().signum() * f64::INFINITY
        } else {
            rad.sin() / cos
        }
    };
    let (x, y) = (tan_deg(x), tan_deg(y));
    let rotation = (-x).atan2(y).to_degrees().rem_euclid(360.0).round() as u16 % 360;
    (
        rotation,
        x.hypot(y).atan().to_degrees().round().clamp(0.0, 90.0) as u8,
    )
}

/// Turns a pen event 180 degrees around the picture's centre (`(wf/2, hf/2)`), matching an
/// upside-down iOS display: position, tilt axes and barrel roll all rotate with the picture.
pub(super) fn flip_pen_event(event: &SDL_Event, wf: f32, hf: f32) -> SDL_Event {
    let mut flipped = *event;
    // SAFETY: union member selected by SDL event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_PEN_MOTION => {
                flipped.pmotion.x = wf - flipped.pmotion.x;
                flipped.pmotion.y = hf - flipped.pmotion.y;
            }
            SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                flipped.ptouch.x = wf - flipped.ptouch.x;
                flipped.ptouch.y = hf - flipped.ptouch.y;
            }
            SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                flipped.pbutton.x = wf - flipped.pbutton.x;
                flipped.pbutton.y = hf - flipped.pbutton.y;
            }
            SDL_EVENT_PEN_AXIS => {
                flipped.paxis.x = wf - flipped.paxis.x;
                flipped.paxis.y = hf - flipped.paxis.y;
                if flipped.paxis.value.is_finite() {
                    match flipped.paxis.axis {
                        SDL_PEN_AXIS_XTILT | SDL_PEN_AXIS_YTILT => {
                            flipped.paxis.value = -flipped.paxis.value;
                        }
                        SDL_PEN_AXIS_ROTATION => {
                            flipped.paxis.value = (flipped.paxis.value + 180.0).rem_euclid(360.0);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    flipped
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
            in_proximity: true,
            sent: false,
            seen: None,
            down: false,
            pending_up: false,
            pending: None,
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
            match event {
                touch_event::HOVER | touch_event::DOWN | touch_event::MOVE => {
                    self.seen = Some(self.position);
                }
                touch_event::BUTTON_ONLY => {}
                _ => self.seen = None,
            }
            if event == touch_event::HOVER_LEAVE {
                self.sent = false;
                self.down = false;
                self.pending_up = false;
            } else {
                self.sent = true;
                if matches!(event, touch_event::UP | touch_event::CANCEL) {
                    self.down = false;
                    self.pending_up = false;
                }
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

    /// Whether a pen stroke is currently touching down on the stream picture.
    pub fn pen_down(&self) -> bool {
        self.pen.as_ref().is_some_and(|p| p.down)
    }

    /// Whether a coalesced pen hover/move sample is waiting to be sent.
    pub fn has_pending_pen(&self) -> bool {
        self.pen.as_ref().is_some_and(|p| p.pending.is_some())
    }

    /// Sends any pending coalesced pen sample once all axis events for the current drain pass
    /// have been folded in.
    pub fn flush_pen(&mut self, queue: &mut InputQueue) {
        self.flush_pending_ends(queue);
        if let Some(pen) = self.pen.as_mut()
            && let Some(pending) = pen.pending.take()
        {
            let _ = pen.send(pending.action, queue);
        }
    }

    /// Ends a hovering pen on the PC (for example when the Pencil moves over the shortcut panel),
    /// without disturbing an active stroke that started on the canvas.
    pub fn leave_hover(&mut self, queue: &mut InputQueue) {
        self.flush_pending_ends(queue);
        if let Some(pen) = self.pen.as_mut()
            && !pen.down
        {
            pen.pending = None;
            if pen.sent {
                let _ = pen.send(touch_event::HOVER_LEAVE, queue);
            }
        }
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
        if let Some(mut pen) = self.pen.take() {
            pen.pending = None;
            if pen.sent || pen.down {
                pen.state = SDL_PenInputFlags(0);
                if pen.down || pen.pending_up {
                    let _ = pen.send(touch_event::CANCEL, queue);
                }
                let _ = pen.send(touch_event::HOVER_LEAVE, queue);
            }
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
                if let Some(pen) = self.pen.as_mut()
                    && pen.id == event.pproximity.which
                {
                    pen.pending = None;
                    pen.state = SDL_PenInputFlags(0);
                    pen.in_proximity = false;
                    if pen.sent || pen.down {
                        if pen.down || pen.pending_up {
                            let _ = pen.send(touch_event::CANCEL, queue);
                        }
                        let _ = pen.send(touch_event::HOVER_LEAVE, queue);
                    }
                }
                return;
            }
            let (id, state, x, y, timestamp) = match kind {
                SDL_EVENT_PEN_MOTION => {
                    let e = event.pmotion;
                    (e.which, e.pen_state, e.x, e.y, e.timestamp)
                }
                SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                    let e = event.ptouch;
                    (e.which, e.pen_state, e.x, e.y, e.timestamp)
                }
                SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                    let e = event.pbutton;
                    (e.which, e.pen_state, e.x, e.y, e.timestamp)
                }
                SDL_EVENT_PEN_AXIS => {
                    let e = event.paxis;
                    (e.which, e.pen_state, e.x, e.y, e.timestamp)
                }
                _ => return,
            };
            if self
                .pen
                .as_ref()
                .is_some_and(|p| p.id != id && !p.in_proximity && !p.sent && !p.down)
            {
                self.pen = None;
            }
            let pen = self.pen.get_or_insert_with(|| Pen::new(id));
            // The wire carries one pen; a second tablet must not release the first pen's stroke.
            if pen.id != id {
                return;
            }
            pen.in_proximity = true;
            // Flush any pending sample before applying an event from a newer sample or a
            // discrete transition (press, release, button). Pre-press axes at the same spot
            // and timestamp fold straight into DOWN without emitting a redundant HOVER first,
            // but only where the PC already sees the pen: programs that pick the control under
            // the pen by its movement would press the previous one (nightjar #557).
            if let Some(pending) = pen.pending {
                let next_pos = position(x * density, y * density, rect, pen.down);
                let same_sample_axis = kind == SDL_EVENT_PEN_AXIS && timestamp == pending.timestamp;
                let same_press_hover = kind == SDL_EVENT_PEN_DOWN
                    && pending.action == touch_event::HOVER
                    && timestamp == pending.timestamp
                    && next_pos == Some(pending.position)
                    && pen.seen == next_pos;
                if same_press_hover {
                    pen.pending = None;
                } else if !same_sample_axis {
                    pen.pending = None;
                    let _ = pen.send(pending.action, queue);
                }
            }
            if kind == SDL_EVENT_PEN_AXIS {
                let value = event.paxis.value;
                match event.paxis.axis {
                    SDL_PEN_AXIS_PRESSURE if value.is_finite() => {
                        pen.pressure = value.clamp(0.0, 1.0)
                    }
                    SDL_PEN_AXIS_DISTANCE if value.is_finite() => {
                        pen.distance = value.clamp(0.0, 1.0)
                    }
                    SDL_PEN_AXIS_XTILT => {
                        pen.tilt[0] = value.is_finite().then(|| value.clamp(-90.0, 90.0));
                        pen.cached_tilt = tilt(pen.tilt);
                    }
                    SDL_PEN_AXIS_YTILT => {
                        pen.tilt[1] = value.is_finite().then(|| value.clamp(-90.0, 90.0));
                        pen.cached_tilt = tilt(pen.tilt);
                    }
                    // SDL's rotation is the barrel roll, -180 to 180 clockwise from up.
                    SDL_PEN_AXIS_ROTATION => {
                        pen.roll = if value.is_finite() {
                            value.rem_euclid(360.0).round() as u16 % 360
                        } else {
                            ROLL_UNKNOWN
                        };
                    }
                    _ => return,
                }
            }
            let Some(position) = position(x * density, y * density, rect, pen.down) else {
                pen.pending = None;
                if pen.sent {
                    let _ = pen.send(touch_event::HOVER_LEAVE, queue);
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
                SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                    let _ = pen.send(touch_event::BUTTON_ONLY, queue);
                    return;
                }
                _ if pen.down => touch_event::MOVE,
                _ if state & SDL_PEN_INPUT_DOWN != SDL_PenInputFlags(0) => return,
                _ => touch_event::HOVER,
            };
            pen.pending = Some(PendingPen {
                action,
                timestamp,
                position,
            });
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
            touch.flush_pen(&mut q);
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

    /// Host-side inverse of Moonlight's `(rotation, tilt)` used by both Windows and Linux hosts.
    fn host_tilt_axes(rotation: u16, angle: u8) -> (i32, i32) {
        let r = f64::from(rotation).to_radians();
        let t = f64::from(angle.min(90)).to_radians();
        let up = t.cos().max(0.0);
        let along = |side: f64| (side * t.sin()).atan2(up).to_degrees().round() as i32;
        (along((-r).sin()), along((-r).cos()))
    }

    fn decode_pen_wire(data: &[u8]) -> (u8, f32, f32, f32, u16, u8, u16) {
        let (pen, roll) = if let Some(rolled) = rubylight_protocol::pen::PenBarrelRoll::decode(data)
        {
            (*rolled.pen(), rolled.roll())
        } else {
            assert_eq!(data.len(), rubylight_protocol::pen::PEN_BYTES);
            let mut pen = [0u8; rubylight_protocol::pen::PEN_BYTES];
            pen.copy_from_slice(data);
            (pen, ROLL_UNKNOWN)
        };
        let event = pen[8];
        let x = f32::from_le_bytes(pen[12..16].try_into().unwrap());
        let y = f32::from_le_bytes(pen[16..20].try_into().unwrap());
        let pressure = f32::from_le_bytes(pen[20..24].try_into().unwrap());
        let rotation = u16::from_le_bytes([pen[24], pen[25]]);
        let tilt = pen[26];
        (event, x, y, pressure, rotation, tilt, roll)
    }

    #[test]
    fn pencil_tilt_round_trips_upright_flat_eight_directions_and_right_hand_hold() {
        // Upright: (0, 0) -> tilt 0 -> host (0, 0).
        let (rot, angle) = tilt([Some(0.0), Some(0.0)]);
        assert_eq!(angle, 0);
        assert_eq!(host_tilt_axes(rot, angle), (0, 0));

        // Flat (90 deg lean) in all 8 compass directions: f32 tan(90 deg) used to flip sign!
        let flat_cases = [
            (90.0_f32, 0.0_f32, 270u16),
            (90.0, 90.0, 315),
            (0.0, 90.0, 0),
            (-90.0, 90.0, 45),
            (-90.0, 0.0, 90),
            (-90.0, -90.0, 135),
            (0.0, -90.0, 180),
            (90.0, -90.0, 225),
        ];
        for (xt, yt, want_rot) in flat_cases {
            let (rot, angle) = tilt([Some(xt), Some(yt)]);
            assert_eq!((rot, angle), (want_rot, 90), "flat ({xt}, {yt})");
        }

        // Near-flat (89 deg lean) round-trips cleanly through the host inverse too.
        for (xt, yt, want_rot, want_host) in [
            (89.0_f32, 0.0_f32, 270u16, (89, 0)),
            (0.0, 89.0, 0, (0, 89)),
            (-89.0, 0.0, 90, (-89, 0)),
            (0.0, -89.0, 180, (0, -89)),
        ] {
            let (rot, angle) = tilt([Some(xt), Some(yt)]);
            assert_eq!((rot, angle), (want_rot, 89), "near-flat ({xt}, {yt})");
            assert_eq!(host_tilt_axes(rot, angle), want_host, "host near-flat ({xt}, {yt})");
        }

        // 45 deg lean in all 8 directions (diagonals are atan(cos 45) = 35.264 deg).
        let d = 35.2644_f32;
        let mid_cases = [
            (45.0, 0.0, 270u16, (45, 0)),
            (d, d, 315, (35, 35)),
            (0.0, 45.0, 0, (0, 45)),
            (-d, d, 45, (-35, 35)),
            (-45.0, 0.0, 90, (-45, 0)),
            (-d, -d, 135, (-35, -35)),
            (0.0, -45.0, 180, (0, -45)),
            (d, -d, 225, (35, -35)),
        ];
        for (xt, yt, want_rot, want_host) in mid_cases {
            let (rot, angle) = tilt([Some(xt), Some(yt)]);
            assert_eq!((rot, angle), (want_rot, 45), "mid ({xt}, {yt})");
            let (hx, hy) = host_tilt_axes(rot, angle);
            assert!(
                (hx - want_host.0).abs() <= 1 && (hy - want_host.1).abs() <= 1,
                "host mid ({xt}, {yt}): got ({hx}, {hy}) want {want_host:?}"
            );
        }

        // Typical right-hand hold (azimuth +35 deg bottom-right, altitude 55 deg = 35 deg lean).
        let (rot, angle) = tilt([Some(29.839), Some(21.883)]);
        assert_eq!((rot, angle), (305, 35));
        let (hx, hy) = host_tilt_axes(rot, angle);
        assert!((hx - 30).abs() <= 1 && (hy - 22).abs() <= 1, "({hx}, {hy})");
    }

    // nightjar #557: an iPad without Pencil hover reports the place only with the press itself.
    #[test]
    fn a_press_where_the_pc_has_not_seen_the_pen_moves_there_first() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        q.drain(std::time::Instant::now(), false, &mut Vec::new());
        let area = (200, 200);
        let rect = letterbox((160, 90), area);
        let mut sample = |q: &mut InputQueue, ts: u64, x: f32, tip: Option<bool>, lifts: bool| {
            let motion = SDL_Event {
                pmotion: SDL_PenMotionEvent {
                    r#type: SDL_EVENT_PEN_MOTION,
                    timestamp: ts,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_IN_PROXIMITY,
                    x,
                    y: 100.0,
                    ..Default::default()
                },
            };
            let tip = tip.map(|down| SDL_Event {
                ptouch: SDL_PenTouchEvent {
                    r#type: if down {
                        SDL_EVENT_PEN_DOWN
                    } else {
                        SDL_EVENT_PEN_UP
                    },
                    timestamp: ts,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_IN_PROXIMITY,
                    x,
                    y: 100.0,
                    down,
                    ..Default::default()
                },
            });
            // SDL's iPad backend: place, then press; on a lift the other way round.
            let events = if lifts {
                [tip, Some(motion)]
            } else {
                [Some(motion), tip]
            };
            for event in events.into_iter().flatten() {
                touch.handle(&event, rect, area, 1.0, q);
            }
            touch.flush_pen(q);
            let mut out = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut out);
            out.iter()
                .map(|p| decode_pen_wire(&p.data).0)
                .collect::<Vec<_>>()
        };
        let press = vec![touch_event::HOVER, touch_event::DOWN];
        assert_eq!(sample(&mut q, 10, 40.0, Some(true), false), press);
        assert_eq!(
            sample(&mut q, 20, 40.0, Some(false), true),
            [touch_event::UP, touch_event::HOVER]
        );
        // The PC has the pen at the old place: the press at a new one still moves there first.
        assert_eq!(sample(&mut q, 30, 160.0, Some(true), false), press);
        assert_eq!(
            sample(&mut q, 40, 160.0, Some(false), true),
            [touch_event::UP, touch_event::HOVER]
        );
        // Pressed again where it is seen: nothing to add.
        assert_eq!(
            sample(&mut q, 50, 160.0, Some(true), false),
            [touch_event::DOWN]
        );
    }

    #[test]
    fn pen_hover_begin_move_down_lift_leave_and_reentry() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        q.set_pen_barrel_roll(true);
        // Drain the initial EnableHaptics packet queued by InputQueue::new.
        q.drain(std::time::Instant::now(), false, &mut Vec::new());
        // Letterboxed 16:9 picture inside 200x200 surface: rect is (0, 44..156) roughly.
        let area = (200, 200);
        let rect = letterbox((160, 90), area);
        let drain_events = |q: &mut InputQueue| -> Vec<u8> {
            let mut out = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut out);
            out.iter().map(|p| decode_pen_wire(&p.data).0).collect()
        };

        let motion = |ts: u64, x: f32, y: f32, state: SDL_PenInputFlags| SDL_Event {
            pmotion: SDL_PenMotionEvent {
                r#type: SDL_EVENT_PEN_MOTION,
                timestamp: ts,
                which: SDL_PenID(1),
                pen_state: state,
                x,
                y,
                ..Default::default()
            },
        };
        let axis = |ts: u64, x: f32, y: f32, state: SDL_PenInputFlags, axis: SDL_PenAxis, value: f32| SDL_Event {
            paxis: SDL_PenAxisEvent {
                r#type: SDL_EVENT_PEN_AXIS,
                timestamp: ts,
                which: SDL_PenID(1),
                pen_state: state,
                x,
                y,
                axis,
                value,
                ..Default::default()
            },
        };

        // 1. Hover begins & moves inside picture.
        touch.handle(&motion(10, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.handle(&axis(10, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY, SDL_PEN_AXIS_DISTANCE, 0.5), rect, area, 1.0, &mut q);
        touch.handle(&axis(10, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY, SDL_PEN_AXIS_XTILT, 20.0), rect, area, 1.0, &mut q);
        touch.handle(&axis(10, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY, SDL_PEN_AXIS_YTILT, 10.0), rect, area, 1.0, &mut q);
        touch.handle(&axis(10, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY, SDL_PEN_AXIS_ROTATION, -45.0), rect, area, 1.0, &mut q);
        touch.flush_pen(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::HOVER]);

        // 2. Tip touches down: pre-press axes at ts=20 fold straight into DOWN (no HOVER_LEAVE!).
        touch.handle(&motion(20, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.handle(&axis(20, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY, SDL_PEN_AXIS_PRESSURE, 0.6), rect, area, 1.0, &mut q);
        touch.handle(
            &SDL_Event {
                ptouch: SDL_PenTouchEvent {
                    r#type: SDL_EVENT_PEN_DOWN,
                    timestamp: 20,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_IN_PROXIMITY | SDL_PEN_INPUT_DOWN,
                    x: 100.0,
                    y: 100.0,
                    down: true,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        // Active stroke ignores leave_hover (e.g. dragging across the shortcut panel).
        touch.leave_hover(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::DOWN]);

        // 3. Lift tip -> UP, then hover returns cleanly.
        touch.handle(
            &SDL_Event {
                ptouch: SDL_PenTouchEvent {
                    r#type: SDL_EVENT_PEN_UP,
                    timestamp: 30,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_IN_PROXIMITY,
                    x: 100.0,
                    y: 100.0,
                    down: false,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.handle(&motion(40, 105.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.flush_pen(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::UP, touch_event::HOVER]);

        // 4. Moving into the letterbox black bar ends hover with HOVER_LEAVE; moving back resumes.
        touch.handle(&motion(50, 100.0, 2.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.flush_pen(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::HOVER_LEAVE]);
        touch.handle(&motion(60, 100.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.flush_pen(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::HOVER]);

        // 5. Hovering over shortcut panel (`leave_hover`) sends HOVER_LEAVE without CANCEL.
        touch.leave_hover(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::HOVER_LEAVE]);

        // 6. Resume hover, then PROXIMITY_OUT sends HOVER_LEAVE (no CANCEL) and keeps SDL-cached roll.
        touch.handle(&motion(70, 110.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.flush_pen(&mut q);
        let mut out = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut out);
        assert_eq!(decode_pen_wire(&out[0].data).6, 315); // -45 deg CW -> 315 deg CW kept!

        touch.handle(
            &SDL_Event {
                pproximity: SDL_PenProximityEvent {
                    r#type: SDL_EVENT_PEN_PROXIMITY_OUT,
                    timestamp: 80,
                    which: SDL_PenID(1),
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        assert_eq!(drain_events(&mut q), vec![touch_event::HOVER_LEAVE]);

        // Re-entry without new ROTATION axis (SDL deduplicated unchanged axes) still carries roll=315.
        touch.handle(&motion(90, 112.0, 100.0, SDL_PEN_INPUT_IN_PROXIMITY), rect, area, 1.0, &mut q);
        touch.flush_pen(&mut q);
        out.clear();
        q.drain(std::time::Instant::now(), false, &mut out);
        assert_eq!(decode_pen_wire(&out[0].data).0, touch_event::HOVER);
        assert_eq!(decode_pen_wire(&out[0].data).6, 315);

        // 7. Control Center / focus loss (`release`) while hovering sends only HOVER_LEAVE.
        touch.release(&mut q);
        assert_eq!(drain_events(&mut q), vec![touch_event::HOVER_LEAVE]);
    }

    #[test]
    fn pen_roll_known_unknown_negative_and_clear() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        q.set_pen_barrel_roll(true);
        let area = (100, 100);
        let rect = letterbox(area, area);

        let send_axis = |touch: &mut Touch, q: &mut InputQueue, ts: u64, axis: SDL_PenAxis, value: f32| {
            touch.handle(
                &SDL_Event {
                    paxis: SDL_PenAxisEvent {
                        r#type: SDL_EVENT_PEN_AXIS,
                        timestamp: ts,
                        which: SDL_PenID(1),
                        x: 50.0,
                        y: 50.0,
                        axis,
                        value,
                        ..Default::default()
                    },
                },
                rect,
                area,
                1.0,
                q,
            );
            touch.flush_pen(q);
            let mut out = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut out);
            decode_pen_wire(&out.pop().unwrap().data)
        };

        // Without any ROTATION axis (Pencil 2 / USB-C / iPadOS < 17.5): stays ROLL_UNKNOWN.
        let p = send_axis(&mut touch, &mut q, 1, SDL_PEN_AXIS_DISTANCE, 0.4);
        assert_eq!(p.6, ROLL_UNKNOWN);

        // Negative SDL rotation (-90 deg) -> 270 deg clockwise.
        assert_eq!(send_axis(&mut touch, &mut q, 2, SDL_PEN_AXIS_ROTATION, -90.0).6, 270);
        // Positive SDL rotation (45 deg) -> 45 deg clockwise.
        assert_eq!(send_axis(&mut touch, &mut q, 3, SDL_PEN_AXIS_ROTATION, 45.0).6, 45);
        // Boundary wrap (359.6 deg) -> 0 deg clockwise (never 360).
        assert_eq!(send_axis(&mut touch, &mut q, 4, SDL_PEN_AXIS_ROTATION, 359.6).6, 0);
        // Non-finite clears roll back to ROLL_UNKNOWN.
        assert_eq!(send_axis(&mut touch, &mut q, 5, SDL_PEN_AXIS_ROTATION, f32::NAN).6, ROLL_UNKNOWN);

        // Tilt set then cleared by NaN (hover before iPadOS 16.4 after a touch).
        let _ = send_axis(&mut touch, &mut q, 6, SDL_PEN_AXIS_XTILT, 30.0);
        let tilted = send_axis(&mut touch, &mut q, 7, SDL_PEN_AXIS_YTILT, 0.0);
        assert_eq!((tilted.4, tilted.5), (270, 30));
        let cleared = send_axis(&mut touch, &mut q, 8, SDL_PEN_AXIS_XTILT, f32::NAN);
        assert_eq!((cleared.4, cleared.5), (u16::MAX, u8::MAX));
    }

    #[test]
    fn one_complete_packet_per_pencil_sample_and_order_preserved() {
        let mut touch = Touch::default();
        let mut q = InputQueue::new(&HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        });
        q.set_pen_barrel_roll(true);
        // Drain the initial EnableHaptics packet queued by InputQueue::new.
        q.drain(std::time::Instant::now(), false, &mut Vec::new());
        let area = (100, 100);
        let rect = letterbox(area, area);

        // Push all 6 SDL events for one hover sample (motion + 5 axes) at ts = 100.
        touch.handle(
            &SDL_Event {
                pmotion: SDL_PenMotionEvent {
                    r#type: SDL_EVENT_PEN_MOTION,
                    timestamp: 100,
                    which: SDL_PenID(1),
                    x: 40.0,
                    y: 60.0,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        for (axis, value) in [
            (SDL_PEN_AXIS_PRESSURE, 0.0),
            (SDL_PEN_AXIS_XTILT, 30.0),
            (SDL_PEN_AXIS_YTILT, 0.0),
            (SDL_PEN_AXIS_ROTATION, -30.0),
            (SDL_PEN_AXIS_DISTANCE, 0.75),
        ] {
            touch.handle(
                &SDL_Event {
                    paxis: SDL_PenAxisEvent {
                        r#type: SDL_EVENT_PEN_AXIS,
                        timestamp: 100,
                        which: SDL_PenID(1),
                        x: 40.0,
                        y: 60.0,
                        axis,
                        value,
                        ..Default::default()
                    },
                },
                rect,
                area,
                1.0,
                &mut q,
            );
        }

        // Before flush_pen, nothing was pushed into InputQueue (no half-updated early wakeups!).
        let mut packets = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut packets);
        assert!(packets.is_empty(), "half-updated packet must not leave before flush_pen");

        // flush_pen emits exactly ONE complete HOVER packet with position + all 5 axes.
        touch.flush_pen(&mut q);
        q.drain(std::time::Instant::now(), false, &mut packets);
        assert_eq!(packets.len(), 1);
        let (ev, x, y, dist, rot, angle, roll) = decode_pen_wire(&packets[0].data);
        assert_eq!(ev, touch_event::HOVER);
        assert!((x - 0.4).abs() < 1e-5 && (y - 0.6).abs() < 1e-5);
        assert!((dist - 0.75).abs() < 1e-5);
        assert_eq!((rot, angle, roll), (270, 30, 330));

        // Press -> move -> button -> release order is strictly preserved with complete packets.
        packets.clear();
        // Press at ts = 200 with pre-press pressure/position.
        touch.handle(
            &SDL_Event {
                pmotion: SDL_PenMotionEvent {
                    r#type: SDL_EVENT_PEN_MOTION,
                    timestamp: 200,
                    which: SDL_PenID(1),
                    x: 50.0,
                    y: 50.0,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.handle(
            &SDL_Event {
                paxis: SDL_PenAxisEvent {
                    r#type: SDL_EVENT_PEN_AXIS,
                    timestamp: 200,
                    which: SDL_PenID(1),
                    x: 50.0,
                    y: 50.0,
                    axis: SDL_PEN_AXIS_PRESSURE,
                    value: 0.5,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.handle(
            &SDL_Event {
                ptouch: SDL_PenTouchEvent {
                    r#type: SDL_EVENT_PEN_DOWN,
                    timestamp: 200,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_DOWN,
                    x: 50.0,
                    y: 50.0,
                    down: true,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        // Move at ts = 300, then UP at ts = 400 (MOVE must flush before UP).
        touch.handle(
            &SDL_Event {
                pmotion: SDL_PenMotionEvent {
                    r#type: SDL_EVENT_PEN_MOTION,
                    timestamp: 300,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_DOWN,
                    x: 70.0,
                    y: 50.0,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.handle(
            &SDL_Event {
                paxis: SDL_PenAxisEvent {
                    r#type: SDL_EVENT_PEN_AXIS,
                    timestamp: 300,
                    which: SDL_PenID(1),
                    pen_state: SDL_PEN_INPUT_DOWN,
                    x: 70.0,
                    y: 50.0,
                    axis: SDL_PEN_AXIS_PRESSURE,
                    value: 0.9,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.handle(
            &SDL_Event {
                ptouch: SDL_PenTouchEvent {
                    r#type: SDL_EVENT_PEN_UP,
                    timestamp: 400,
                    which: SDL_PenID(1),
                    pen_state: SDL_PenInputFlags(0),
                    x: 70.0,
                    y: 50.0,
                    down: false,
                    ..Default::default()
                },
            },
            rect,
            area,
            1.0,
            &mut q,
        );
        touch.flush_pen(&mut q);
        q.drain(std::time::Instant::now(), false, &mut packets);
        let events: Vec<u8> = packets.iter().map(|p| decode_pen_wire(&p.data).0).collect();
        // The pen went down away from where it hovered, so it moves there first (nightjar #557).
        let (press, moved) = (touch_event::DOWN, touch_event::MOVE);
        assert_eq!(events, vec![touch_event::HOVER, press, moved, touch_event::UP]);
        assert!((decode_pen_wire(&packets[0].data).1 - 0.5).abs() < 1e-5);
        assert!((decode_pen_wire(&packets[1].data).3 - 0.5).abs() < 1e-5);
        assert!((decode_pen_wire(&packets[2].data).1 - 0.7).abs() < 1e-5);
        assert!((decode_pen_wire(&packets[2].data).3 - 0.9).abs() < 1e-5);
    }

    #[test]
    fn flipped_pen_event_rotates_position_tilt_and_roll_180_degrees() {
        let axis = |kind: SDL_PenAxis, value: f32| SDL_Event {
            paxis: SDL_PenAxisEvent {
                r#type: SDL_EVENT_PEN_AXIS,
                x: 25.0,
                y: 10.0,
                axis: kind,
                value,
                ..Default::default()
            },
        };
        // SAFETY: axis events constructed above.
        unsafe {
            let fx = flip_pen_event(&axis(SDL_PEN_AXIS_XTILT, 30.0), 100.0, 80.0).paxis;
            assert_eq!((fx.x, fx.y, fx.value), (75.0, 70.0, -30.0));
            let fy = flip_pen_event(&axis(SDL_PEN_AXIS_YTILT, -15.0), 100.0, 80.0).paxis;
            assert_eq!((fy.x, fy.y, fy.value), (75.0, 70.0, 15.0));
            let fr = flip_pen_event(&axis(SDL_PEN_AXIS_ROTATION, 45.0), 100.0, 80.0).paxis;
            assert_eq!(fr.value, 225.0);
            let fnan = flip_pen_event(&axis(SDL_PEN_AXIS_XTILT, f32::NAN), 100.0, 80.0).paxis;
            assert!(fnan.value.is_nan());
        }
    }
}
