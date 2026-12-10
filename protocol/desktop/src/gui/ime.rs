//! SDL3 IME composition (`SDL_EVENT_TEXT_EDITING`), commit (`SDL_EVENT_TEXT_INPUT`), and
//! candidate-window positioning (`SDL_SetTextInputArea`) for egui text fields.

use egui::{Event, ImeEvent};
use sdl3_sys::everything::*;

/// Reads an SDL text-editing preedit event into egui [`ImeEvent::Preedit`].
pub(super) unsafe fn handle_text_editing(
    composing: &mut bool,
    events: &mut Vec<Event>,
    edit: &SDL_TextEditingEvent,
) {
    let text = if edit.text.is_null() {
        String::new()
    } else {
        // SAFETY: SDL guarantees `edit.text` is NUL-terminated when non-null.
        unsafe { std::ffi::CStr::from_ptr(edit.text) }
            .to_string_lossy()
            .into_owned()
    };
    let chars = text.chars().count();
    let active_range_chars = (edit.start >= 0 && edit.length > 0).then(|| {
        let start = (edit.start as usize).min(chars);
        let end = start.saturating_add(edit.length as usize).min(chars);
        start..end
    });
    if text.is_empty() {
        if *composing {
            *composing = false;
            events.push(Event::Ime(ImeEvent::Preedit {
                text,
                active_range_chars: None,
            }));
        }
    } else {
        *composing = true;
        events.push(Event::Ime(ImeEvent::Preedit {
            text,
            active_range_chars,
        }));
    }
}

/// Reads an SDL committed-text event into egui [`ImeEvent::Commit`] (during IME composition) or
/// [`Event::Text`]. Returns `false` if SDL delivered a null text pointer.
pub(super) unsafe fn handle_text_input(
    composing: &mut bool,
    events: &mut Vec<Event>,
    input: &SDL_TextInputEvent,
) -> bool {
    if input.text.is_null() {
        return false;
    }
    // SAFETY: SDL guarantees `input.text` is NUL-terminated when non-null.
    let text = unsafe { std::ffi::CStr::from_ptr(input.text) }
        .to_string_lossy()
        .into_owned();
    let was_composing = std::mem::take(composing);
    if !text.chars().any(char::is_control) {
        events.push(if was_composing {
            Event::Ime(ImeEvent::Commit(text))
        } else {
            Event::Text(text)
        });
    } else if was_composing {
        events.push(Event::Ime(ImeEvent::Preedit {
            text: String::new(),
            active_range_chars: None,
        }));
    }
    true
}

/// Clears any open IME composition (for example when focus leaves the window).
pub(super) fn clear_composition(composing: &mut bool, events: &mut Vec<Event>) {
    if *composing {
        *composing = false;
        events.push(Event::Ime(ImeEvent::Preedit {
            text: String::new(),
            active_range_chars: None,
        }));
    }
}

/// An egui IME rect and caret offset in SDL window coordinates: egui points times `factor`
/// (the caller's `zoom * pixels_per_point / density`, as the mouse path's `density /
/// pixels_per_point` inverted). Pure, so the scaling is tested without a window.
pub(super) fn text_input_area(rect: egui::Rect, cursor_rect: egui::Rect, factor: f32) -> ([i32; 4], i32) {
    let x = (rect.min.x * factor).round() as i32;
    let y = (rect.min.y * factor).round() as i32;
    let w = (rect.width() * factor).round().max(1.0) as i32;
    let h = (rect.height() * factor).round().max(1.0) as i32;
    let cursor = ((cursor_rect.min.x - rect.min.x) * factor).round().max(0.0) as i32;
    ([x, y, w, h], cursor)
}

/// Updates SDL3's text-input candidate rect and starts/stops text input on `window`.
/// `factor` turns egui points into window coordinates (see [`text_input_area`]).
pub(super) unsafe fn sync_platform_text_input(
    window: *mut SDL_Window,
    ime_area: &mut Option<([i32; 4], i32)>,
    ime: Option<egui::output::IMEOutput>,
    factor: f32,
) {
    let area = ime.map(|ime| {
        let (key, cursor) = text_input_area(ime.rect, ime.cursor_rect, factor);
        let rect = SDL_Rect { x: key[0], y: key[1], w: key[2], h: key[3] };
        (rect, cursor, (key, cursor))
    });
    let wants_text = area.is_some();
    // SAFETY: `window` is a live SDL_Window supplied by the caller.
    unsafe {
        if let Some((rect, cursor, key)) = area {
            if *ime_area != Some(key) {
                SDL_SetTextInputArea(window, &rect, cursor);
                *ime_area = Some(key);
            }
        } else {
            *ime_area = None;
        }
        if wants_text != SDL_TextInputActive(window) {
            if wants_text {
                SDL_StartTextInput(window);
            } else {
                SDL_StopTextInput(window);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};

    /// The candidate rect scales by the whole factor (zoom and the display scale over the
    /// pixel density), not by the zoom alone: at 200 % display scale, 1.5 zoom (factor 3 on a
    /// density-1 display) a 10×20 field at (5, 7) with the caret 4 points in lands at
    /// (15, 21), 30×60, caret 12.
    #[test]
    fn the_text_input_area_scales_points_by_the_full_factor() {
        let rect = Rect::from_min_size(Pos2::new(5.0, 7.0), Vec2::new(10.0, 20.0));
        let cursor = Rect::from_min_size(Pos2::new(9.0, 7.0), Vec2::new(0.0, 20.0));
        assert_eq!(text_input_area(rect, cursor, 3.0), ([15, 21, 30, 60], 12));
        assert_eq!(text_input_area(rect, cursor, 1.0), ([5, 7, 10, 20], 4));
        // A zero-sized rect still gets a 1×1 candidate window.
        let empty = Rect::from_min_size(Pos2::new(5.0, 7.0), Vec2::ZERO);
        assert_eq!(text_input_area(empty, cursor, 2.0).0[2..], [1, 1]);
    }
}
