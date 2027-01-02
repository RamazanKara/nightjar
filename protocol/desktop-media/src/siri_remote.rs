//! UIKit trackpad input and physical Siri Remote availability on tvOS.

use sdl3_sys::everything::*;
use std::time::{Duration, Instant};

#[cfg(target_os = "tvos")]
const GATE_HINT: &std::ffi::CStr = c"NIGHTJAR_TVOS_REMOTE_POINTER";
const SELECT_SOURCE: SDL_KeyboardID = SDL_KeyboardID(u32::MAX);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RemoteEvent {
    Move { dx: f32, dy: f32 },
    Button { down: bool },
    Lost,
}

/// Classifies only the Select events UIKit earmarked for the pointer, leaving Return alone.
pub fn pointer_select(event: &SDL_Event) -> bool {
    // SAFETY: key fields are only read for key events.
    unsafe {
        matches!(
            SDL_EventType(event.r#type),
            SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP
        ) && event.key.which == SELECT_SOURCE
    }
}

pub(crate) fn select_edge(event: &SDL_Event) -> Option<RemoteEvent> {
    if !pointer_select(event) {
        return None;
    }
    // SAFETY: pointer_select checks the event type.
    let key = unsafe { event.key };
    (!key.repeat).then_some(RemoteEvent::Button { down: key.down })
}

/// Identifies actual UIKit indirect contacts, including motion and cancellation.
pub(crate) fn indirect_touch(event: &SDL_Event) -> bool {
    // SAFETY: finger fields only for finger events. Called with SDL video up on the main thread.
    unsafe {
        matches!(
            SDL_EventType(event.r#type),
            SDL_EVENT_FINGER_DOWN
                | SDL_EVENT_FINGER_MOTION
                | SDL_EVENT_FINGER_UP
                | SDL_EVENT_FINGER_CANCELED
        ) && SDL_GetTouchDeviceType(event.tfinger.touchID) == SDL_TOUCH_DEVICE_INDIRECT_RELATIVE
    }
}

#[derive(Default)]
pub(crate) struct Contact {
    anchor: Option<(SDL_TouchID, SDL_FingerID)>,
    /// The finger came down and has not moved yet.
    fresh: bool,
    moved: bool,
    seen: bool,
}

impl Contact {
    pub(crate) fn handle(&mut self, finger: SDL_TouchFingerEvent) -> Option<RemoteEvent> {
        let id = (finger.touchID, finger.fingerID);
        match finger.r#type {
            SDL_EVENT_FINGER_DOWN if self.anchor.is_none() => {
                self.anchor = Some(id);
                self.fresh = true;
                if !self.seen {
                    eprintln!("nightjar: Siri Remote pointer first contact");
                    self.seen = true;
                }
            }
            SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED if self.anchor == Some(id) => {
                self.anchor = None;
            }
            SDL_EVENT_FINGER_MOTION
                if self.anchor == Some(id)
                    && finger.dx.is_finite()
                    && finger.dy.is_finite()
                    && (finger.dx != 0.0 || finger.dy != 0.0) =>
            {
                // tvOS waits until it is sure that a finger moves, and then tells of all of it at
                // once: a jump, which made small corrections impossible.
                if std::mem::take(&mut self.fresh) {
                    return None;
                }
                if !self.moved {
                    eprintln!("nightjar: Siri Remote pointer contact moved");
                    self.moved = true;
                }
                return Some(RemoteEvent::Move {
                    dx: finger.dx * 1280.0,
                    dy: finger.dy * 720.0,
                });
            }
            _ => {}
        }
        None
    }
}

/// How long a press lasts that is a click: the finger rolls a little as it pushes the clickpad down.
const CLICK: Duration = Duration::from_millis(350);

/// How long the finger rolls back once it lets go.
const LET_GO: Duration = Duration::from_millis(350);

/// The finger rolls already as it starts to push, this long before the press counts.
const PUSHES: Duration = Duration::from_millis(120);

/// How far a finger goes, in pixels of a 1080p picture, before it means to move the pointer: with
/// the button down longer than a click or just let go, and during the click itself.
const MEANT: f32 = 24.0;
const MEANT_IN_CLICK: f32 = 120.0;
/// The same where the finger rolls: down as it pushes, up as it lets go. In a log of an Apple TV,
/// clicks moved the pointer up to 32 that way.
const ROLLS: f32 = 40.0;

/// Whether the finger only rolled by `x` and `y`, which is down for `down`, or up.
fn rolled(x: f32, y: f32, down: bool) -> bool {
    let this_way = if down { y } else { -y };
    let most = if this_way >= 2.0 * x.abs() {
        ROLLS
    } else {
        MEANT
    };
    x.hypot(y) <= most
}

/// How fast the finger is, over this long, decides how far the pointer goes.
const PACE: Duration = Duration::from_millis(80);

/// The share of its way that a finger slower than `SLOW` moves the pointer. It grows until the whole
/// way at `FAST`. Both in counts a second: one over the clickpad is 1280.
const AIMS: f32 = 0.4;
const SLOW: f32 = 130.0;
const FAST: f32 = 900.0;

/// Lets a slow finger aim.
#[derive(Default)]
pub(crate) struct Aim {
    recent: Vec<(Instant, f32)>,
}

impl Aim {
    /// What `event` moves the pointer by.
    pub(crate) fn at(&mut self, event: RemoteEvent, now: Instant) -> RemoteEvent {
        let RemoteEvent::Move { dx, dy } = event else {
            return event;
        };
        self.recent.retain(|(at, _)| now.duration_since(*at) < PACE);
        self.recent.push((now, dx.hypot(dy)));
        let pace = self.recent.iter().map(|(_, way)| way).sum::<f32>() / PACE.as_secs_f32();
        let share = AIMS + (1.0 - AIMS) * ((pace - SLOW) / (FAST - SLOW)).clamp(0.0, 1.0);
        RemoteEvent::Move {
            dx: dx * share,
            dy: dy * share,
        }
    }
}

/// Keeps the pointer where it is while the finger clicks.
#[derive(Default)]
pub(crate) struct Steady {
    /// The button that went down or up last, and when; `None` once the finger moves the pointer.
    edge: Option<(bool, Instant)>,
    /// How far the finger went since then without moving the pointer.
    x: f32,
    y: f32,
    /// The click is over, and only what the finger does from then on counts.
    held: bool,
    /// What the finger did in the last [`PUSHES`] that moved the pointer, and how far that went.
    recent: Vec<(Instant, [f32; 2], [f32; 2])>,
    aim: Aim,
}

impl Steady {
    /// What takes the pointer back to where it was before the finger pushed, as the button goes
    /// down. Nothing for a finger that was on its way: it went too far for a push.
    pub(crate) fn back(&self, now: Instant) -> Option<RemoteEvent> {
        let (mut finger, mut pointer) = ([0.0; 2], [0.0; 2]);
        for (_, by, went) in self
            .recent
            .iter()
            .filter(|(at, ..)| now.duration_since(*at) < PUSHES)
        {
            finger = [finger[0] + by[0], finger[1] + by[1]];
            pointer = [pointer[0] + went[0], pointer[1] + went[1]];
        }
        let pushed = finger != [0.0; 2] && rolled(finger[0], finger[1], true);
        pushed.then_some(RemoteEvent::Move {
            dx: -pointer[0],
            dy: -pointer[1],
        })
    }

    /// What `event` does to the pointer, if anything. What the finger did before it meant to move is
    /// left out, so that the pointer doesn't jump.
    pub(crate) fn passes(&mut self, event: RemoteEvent, now: Instant) -> Option<RemoteEvent> {
        if !self.follow(event, now) {
            return None;
        }
        let goes = self.aim.at(event, now);
        if let (RemoteEvent::Move { dx, dy }, RemoteEvent::Move { dx: x, dy: y }) = (event, goes) {
            self.recent
                .retain(|(at, ..)| now.duration_since(*at) < PUSHES);
            self.recent.push((now, [dx, dy], [x, y]));
        }
        Some(goes)
    }

    fn follow(&mut self, event: RemoteEvent, now: Instant) -> bool {
        let (dx, dy) = match event {
            RemoteEvent::Move { dx, dy } => (dx, dy),
            RemoteEvent::Button { down } => {
                *self = Self {
                    edge: Some((down, now)),
                    ..Self::default()
                };
                return true;
            }
            RemoteEvent::Lost => {
                *self = Self::default();
                return true;
            }
        };
        let Some((down, since)) = self.edge else {
            return true;
        };
        let age = now.duration_since(since);
        if !down && age >= LET_GO {
            self.edge = None;
            return true;
        }
        if down && age >= CLICK && !self.held {
            (self.x, self.y, self.held) = (0.0, 0.0, true);
        }
        self.x += dx;
        self.y += dy;
        let meant = if !down {
            !rolled(self.x, self.y, false)
        } else if self.held {
            self.x.hypot(self.y) > MEANT
        } else {
            self.x.hypot(self.y) > MEANT_IN_CLICK
        };
        if meant {
            self.edge = None;
        }
        self.edge.is_none()
    }
}

#[cfg(target_os = "tvos")]
mod native {
    use std::{cell::Cell, num::NonZeroU64};

    thread_local! {
        static OBSERVER: Cell<Option<Observer>> = const { Cell::new(None) };
        static GENERATION: Cell<u64> = const { Cell::new(0) };
    }

    #[derive(Clone, Copy)]
    struct Observer {
        generation: NonZeroU64,
        wake: fn(),
        lost: bool,
    }

    unsafe extern "C" {
        fn nj_siri_remote_available() -> bool;
        fn nj_siri_remote_arm(generation: u64, lost: extern "C" fn(u64)) -> bool;
        fn nj_siri_remote_disarm();
    }

    extern "C" fn lost(generation: u64) {
        let wake = OBSERVER.with(|slot| {
            let mut observer = slot.get()?;
            if observer.generation.get() != generation || observer.lost {
                return None;
            }
            observer.lost = true;
            slot.set(Some(observer));
            Some(observer.wake)
        });
        if let Some(wake) = wake {
            wake();
        }
    }

    pub(super) fn available() -> bool {
        // SAFETY: reads the currently connected GameController devices.
        unsafe { nj_siri_remote_available() }
    }

    pub(super) fn arm(wake: fn()) -> bool {
        if OBSERVER.with(|slot| slot.get().is_some()) {
            return false;
        }
        let generation = GENERATION.with(|counter| {
            let next = NonZeroU64::new(counter.get().wrapping_add(1)).unwrap_or(NonZeroU64::MIN);
            counter.set(next.get());
            next
        });
        // SAFETY: main-thread observer invokes the static callback on the main queue.
        if !unsafe { nj_siri_remote_arm(generation.get(), lost) } {
            return false;
        }
        OBSERVER.with(|slot| {
            slot.set(Some(Observer {
                generation,
                wake,
                lost: false,
            }))
        });
        true
    }

    pub(super) fn disconnected() -> bool {
        OBSERVER.with(|slot| slot.get().is_some_and(|observer| observer.lost))
    }

    pub(super) fn disarm() {
        OBSERVER.with(|slot| slot.set(None));
        // SAFETY: removes the installed main-thread observer.
        unsafe { nj_siri_remote_disarm() }
    }
}

pub fn available() -> bool {
    #[cfg(target_os = "tvos")]
    {
        native::available()
    }
    #[cfg(not(target_os = "tvos"))]
    {
        false
    }
}

/// The active gate owns both the disconnect observer and UIKit gesture suppression.
pub(crate) struct RemoteCapture {
    pub(crate) opened_at: u64,
    _main_thread: std::marker::PhantomData<*mut ()>,
}

impl RemoteCapture {
    pub(crate) fn arm(wake: fn()) -> Option<Self> {
        #[cfg(target_os = "tvos")]
        {
            if !native::arm(wake) {
                return None;
            }
            // SAFETY: the UIKit hint callback runs synchronously on the main thread.
            let capture = unsafe {
                Self {
                    opened_at: SDL_GetTicksNS(),
                    _main_thread: std::marker::PhantomData,
                }
            };
            if !unsafe { SDL_SetHint(GATE_HINT.as_ptr(), c"1".as_ptr()) } {
                return None;
            }
            Some(capture)
        }
        #[cfg(not(target_os = "tvos"))]
        {
            let _ = wake;
            None
        }
    }

    pub(crate) fn disconnected(&self) -> bool {
        #[cfg(target_os = "tvos")]
        {
            native::disconnected()
        }
        #[cfg(not(target_os = "tvos"))]
        {
            false
        }
    }
}

impl Drop for RemoteCapture {
    fn drop(&mut self) {
        #[cfg(target_os = "tvos")]
        {
            // SAFETY: the capture only lives on the main thread.
            unsafe {
                SDL_SetHint(GATE_HINT.as_ptr(), c"0".as_ptr());
            }
            native::disarm();
        }
    }
}

#[cfg(test)]
mod tests;
