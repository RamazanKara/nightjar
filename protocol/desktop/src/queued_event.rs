//! An SDL event kept past the pass that delivered it, which is how iOS and tvOS hand events on.
//! SDL frees an event's strings at its next pump, and a backgrounded app queues without reading.

use std::ffi::{CStr, CString};

use sdl3_sys::everything::*;

/// An event with its own copy of the text it points to.
pub(crate) struct QueuedEvent {
    event: SDL_Event,
    // Its bytes stay where they are when this struct moves.
    _text: Option<CString>,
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
        Self { event, _text: text }
    }

    /// Text belongs to the field that had focus before the interruption.
    pub(crate) fn survives_background(&self) -> bool {
        // SAFETY: every SDL event starts with its type.
        !matches!(
            SDL_EventType(unsafe { self.event.r#type }),
            SDL_EVENT_TEXT_INPUT | SDL_EVENT_TEXT_EDITING
        )
    }

    pub(crate) fn event(&self) -> &SDL_Event {
        &self.event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
