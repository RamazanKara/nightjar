//! An SDL event kept past the pass that delivered it, which is how iOS and tvOS hand events on.
//! SDL frees an event's strings at its next pump, and a backgrounded app queues without reading.

use std::ffi::{CStr, CString};
use std::sync::Mutex;

use sdl3_sys::everything::*;

/// Suspension closes remote capture and releases held buttons. Keep device
/// changes, physical button edges and deep links for the next foreground pass.
fn discard_tv_sample(event: &SDL_Event) -> bool {
    // SAFETY: every SDL event starts with its type.
    matches!(
        SDL_EventType(unsafe { event.r#type }),
        SDL_EVENT_FINGER_DOWN
            | SDL_EVENT_FINGER_MOTION
            | SDL_EVENT_FINGER_UP
            | SDL_EVENT_FINGER_CANCELED
            | SDL_EVENT_MOUSE_MOTION
            | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
    ) || remote_press(event)
        || nightjar_desktop_media::siri_remote::pointer_select(event)
}

/// A press of the Siri Remote (SDL's global keyboard), which would act on what the player sees after
/// the interruption. Releases stay: without their press they do nothing.
fn remote_press(event: &SDL_Event) -> bool {
    // SAFETY: the type says which member of the union is set.
    unsafe {
        SDL_EventType(event.r#type) == SDL_EVENT_KEY_DOWN && event.key.which == SDL_KeyboardID(0)
    }
}

/// An event with its own copy of the text it points to.
pub(crate) struct QueuedEvent {
    event: SDL_Event,
    // Its bytes stay where they are when this struct moves.
    text: Option<CString>,
}

impl QueuedEvent {
    /// # Safety
    /// `event` comes from SDL and no pump has run since it was delivered.
    pub(crate) unsafe fn new(event: &SDL_Event) -> Self {
        let mut event = *event;
        // SAFETY: the type says which member of the union is set.
        let slot = unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_TEXT_INPUT => Some(&mut event.text.text),
                SDL_EVENT_TEXT_EDITING => Some(&mut event.edit.text),
                // The links iOS opens the app with.
                SDL_EVENT_DROP_FILE => Some(&mut event.drop.data),
                _ => None,
            }
        };
        let text = slot.and_then(|slot| {
            // SAFETY: SDL's strings are NUL-terminated and alive, as the caller says.
            let copy = (!slot.is_null()).then(|| unsafe { CStr::from_ptr(*slot) }.to_owned())?;
            *slot = copy.as_ptr();
            Some(copy)
        });
        Self { event, text }
    }

    /// Text belongs to the field that had focus before the interruption, and on an Apple TV a press
    /// of the remote to what was on the screen.
    fn survives(&self, apple_tv: bool) -> bool {
        // SAFETY: every SDL event starts with its type.
        !(apple_tv && remote_press(&self.event))
            && !matches!(
                SDL_EventType(unsafe { self.event.r#type }),
                SDL_EVENT_TEXT_INPUT | SDL_EVENT_TEXT_EDITING
            )
    }

    pub(crate) fn is_apple_page_link(&self) -> bool {
        // SAFETY: every SDL event starts with its type.
        SDL_EventType(unsafe { self.event.r#type }) == SDL_EVENT_DROP_FILE
            && self
                .text
                .as_ref()
                .and_then(|text| text.to_str().ok())
                .is_some_and(crate::apple_page_link::is_page_link)
    }

    pub(crate) fn event(&self) -> &SDL_Event {
        &self.event
    }
}

/// The events that wait for the next pass, and those dropped before one saw them.
#[derive(Default)]
pub(crate) struct Inbox {
    apple_tv: bool,
    waiting: Mutex<Vec<QueuedEvent>>,
    dropped: Mutex<Vec<SDL_Event>>,
}

impl Inbox {
    pub(crate) fn new(apple_tv: bool) -> Self {
        Self {
            apple_tv,
            ..Self::default()
        }
    }

    /// No pass takes events in the background. An Apple TV's stale swipes and controller samples
    /// must not pile up until it wakes.
    ///
    /// # Safety
    /// `event` comes from SDL and no pump has run since it was delivered.
    pub(crate) unsafe fn deliver(&self, event: &SDL_Event, background: bool) {
        if self.apple_tv && background && discard_tv_sample(event) {
            self.drop_event(*event);
        } else if let Ok(mut waiting) = self.waiting.lock() {
            // SAFETY: as the caller says.
            waiting.push(unsafe { QueuedEvent::new(event) });
        }
    }

    /// The app is in front again: what belonged to the moment it left goes.
    pub(crate) fn foreground(&self) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.retain(|queued| {
                let survives = queued.survives(self.apple_tv);
                if !survives {
                    self.drop_event(queued.event);
                }
                survives
            });
        }
    }

    fn drop_event(&self, event: SDL_Event) {
        if let Ok(mut dropped) = self.dropped.lock() {
            dropped.push(event);
        }
    }

    /// Tells `dispatched` of each dropped event once. The stream's event filter has counted them, and
    /// until then it keeps later input waiting behind them.
    pub(crate) fn release_dropped(&self, dispatched: impl FnMut(&SDL_Event)) {
        if let Ok(mut dropped) = self.dropped.lock() {
            dropped.iter().for_each(dispatched);
            dropped.clear();
        }
    }

    /// Moves what waits behind the events already in `pass`.
    pub(crate) fn take(&self, pass: &mut Vec<QueuedEvent>) {
        if let Ok(mut waiting) = self.waiting.lock() {
            if pass.is_empty() {
                std::mem::swap(pass, &mut *waiting);
            } else {
                // A stream can end before polling the earlier batch.
                pass.append(&mut waiting);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suspended_tv_discards_pointer_samples_but_keeps_lifecycle_and_keys() {
        for (kind, discard) in [
            (SDL_EVENT_FINGER_MOTION, true),
            (SDL_EVENT_GAMEPAD_SENSOR_UPDATE, true),
            (SDL_EVENT_GAMEPAD_REMOVED, false),
            (SDL_EVENT_DROP_FILE, false),
            (SDL_EVENT_KEY_UP, false),
        ] {
            let mut event = SDL_Event::default();
            event.r#type = kind.0;
            assert_eq!(discard_tv_sample(&event), discard);
        }
    }

    #[test]
    fn a_press_of_the_remote_is_not_replayed_after_the_background() {
        for (kind, keyboard, replayed) in [
            (SDL_EVENT_KEY_DOWN, 0, false),
            (SDL_EVENT_KEY_UP, 0, true),
            (SDL_EVENT_KEY_DOWN, 7, true),
        ] {
            let mut event = SDL_Event::default();
            event.key.r#type = kind;
            event.key.which = SDL_KeyboardID(keyboard);
            assert_eq!(discard_tv_sample(&event), !replayed);
            // SAFETY: a key event has no strings.
            let queued = unsafe { QueuedEvent::new(&event) };
            assert_eq!(queued.survives(true), replayed);
            assert!(queued.survives(false), "an iPhone's keyboard");
        }
    }

    /// The event filter counts both kinds. One that is never released holds controllers, keyboards
    /// and clicks back for the rest of the stream.
    #[test]
    fn every_dropped_event_is_released_once() {
        let key = |keyboard| {
            let mut event = SDL_Event::default();
            event.key.r#type = SDL_EVENT_KEY_DOWN;
            event.key.which = SDL_KeyboardID(keyboard);
            event
        };
        let mut sensor = SDL_Event::default();
        sensor.r#type = SDL_EVENT_GAMEPAD_SENSOR_UPDATE.0;
        let inbox = Inbox::new(true);
        let released = || {
            let mut kinds = Vec::new();
            // SAFETY: every SDL event starts with its type.
            inbox.release_dropped(|event| kinds.push(unsafe { event.r#type }));
            kinds
        };
        // SAFETY: none of these events has strings.
        unsafe {
            // Queued just before the app left the front, then what comes in the background.
            inbox.deliver(&key(0), false);
            inbox.deliver(&sensor, true);
            inbox.deliver(&key(0), true);
            inbox.deliver(&key(7), true);
        }
        assert_eq!(
            released(),
            [SDL_EVENT_GAMEPAD_SENSOR_UPDATE.0, SDL_EVENT_KEY_DOWN.0]
        );
        assert!(released().is_empty(), "once");
        inbox.foreground();
        assert_eq!(released(), [SDL_EVENT_KEY_DOWN.0]);
        let mut pass = Vec::new();
        inbox.take(&mut pass);
        assert_eq!(pass.len(), 1, "the paired keyboard's key goes on");
    }

    #[test]
    fn queued_apple_page_drops_are_recognizable_after_the_sdl_callback() {
        for (url, page_link) in [
            (c"rubylight://nightjar/pcs", true),
            (c"rubylight://nightjar/games?extra", true),
            (c"rubylight://pair?v=1", false),
        ] {
            // SAFETY: set the discriminant and payload of an SDL drop event.
            let queued = unsafe {
                let mut event: SDL_Event = std::mem::zeroed();
                event.r#type = SDL_EVENT_DROP_FILE.0;
                event.drop.data = url.as_ptr();
                QueuedEvent::new(&event)
            };
            assert!(queued.survives(false));
            assert_eq!(queued.is_apple_page_link(), page_link);
        }
    }

    #[test]
    fn queued_text_outlives_sdls_string() {
        for kind in [
            SDL_EVENT_TEXT_INPUT,
            SDL_EVENT_TEXT_EDITING,
            SDL_EVENT_DROP_FILE,
        ] {
            let mut buffer = *b"typed\0";
            // SAFETY: a zeroed union, then the fields of one member.
            let queued = unsafe {
                let mut event: SDL_Event = std::mem::zeroed();
                event.r#type = kind.0;
                let text = buffer.as_ptr().cast();
                match kind {
                    SDL_EVENT_TEXT_INPUT => event.text.text = text,
                    SDL_EVENT_TEXT_EDITING => event.edit.text = text,
                    _ => event.drop.data = text,
                }
                QueuedEvent::new(&event)
            };
            // What SDL's next pump does to it.
            buffer.copy_from_slice(b"freed\0");
            let moved = Box::new(queued);
            assert_eq!(moved.survives(false), kind == SDL_EVENT_DROP_FILE);
            assert!(!moved.is_apple_page_link());
            // SAFETY: the member just written for this type.
            let text = unsafe {
                let event = moved.event();
                CStr::from_ptr(match kind {
                    SDL_EVENT_TEXT_INPUT => event.text.text,
                    SDL_EVENT_TEXT_EDITING => event.edit.text,
                    _ => event.drop.data,
                })
            };
            assert_eq!(text, c"typed");
            std::hint::black_box(&buffer);
        }
    }
}
