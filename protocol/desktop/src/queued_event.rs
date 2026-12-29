//! An SDL event kept past the pass that delivered it, which is how iOS and tvOS hand events on.
//! SDL frees an event's strings at its next pump, and a backgrounded app queues without reading.

use std::ffi::{CStr, CString};

use sdl3_sys::everything::*;

/// Suspension closes remote capture and releases held buttons. Keep device
/// changes, physical button edges and deep links for the next foreground pass.
#[cfg(any(target_os = "tvos", test))]
pub(crate) fn discard_tv_sample(event: &SDL_Event) -> bool {
    // SAFETY: every SDL event starts with its type.
    matches!(
        SDL_EventType(unsafe { event.r#type }),
        SDL_EVENT_FINGER_DOWN
            | SDL_EVENT_FINGER_MOTION
            | SDL_EVENT_FINGER_UP
            | SDL_EVENT_FINGER_CANCELED
            | SDL_EVENT_MOUSE_MOTION
            | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
    ) || nightjar_desktop_media::siri_remote::pointer_select(event)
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

    /// Text belongs to the field that had focus before the interruption.
    pub(crate) fn survives_background(&self) -> bool {
        // SAFETY: every SDL event starts with its type.
        !matches!(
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
            assert!(queued.survives_background());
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
            assert_eq!(moved.survives_background(), kind == SDL_EVENT_DROP_FILE);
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
