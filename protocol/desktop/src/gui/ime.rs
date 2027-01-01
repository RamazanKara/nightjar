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
pub(super) fn text_input_area(
    rect: egui::Rect,
    cursor_rect: egui::Rect,
    factor: f32,
) -> ([i32; 4], i32) {
    let x = (rect.min.x * factor).round() as i32;
    let y = (rect.min.y * factor).round() as i32;
    let w = (rect.width() * factor).round().max(1.0) as i32;
    let h = (rect.height() * factor).round().max(1.0) as i32;
    let cursor = ((cursor_rect.min.x - rect.min.x) * factor).round().max(0.0) as i32;
    ([x, y, w, h], cursor)
}

/// The focused egui field, for Apple TV's keyboard, which covers the app and shows a field of its
/// own.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Field {
    /// What it has. Of a password egui tells dots only, one for each character.
    pub text: String,
    /// What it is called.
    title: Option<String>,
    password: bool,
}

/// The focused field. Only the tree for screen readers holds it in every frame: `None` without it.
pub(super) fn field(ctx: &egui::Context, output: &egui::PlatformOutput) -> Option<Field> {
    output.ime?;
    let tree = output.accesskit_update.as_ref()?;
    let (_, field) = tree.nodes.iter().find(|(id, _)| *id == tree.focus)?;
    // A number that is edited as text keeps its own role.
    Some(Field {
        text: field.value().unwrap_or_default().to_owned(),
        title: crate::ui::field_name(ctx).or_else(|| field.label().map(str::to_owned)),
        password: field.role() == egui::accesskit::Role::PasswordInput,
    })
}

/// Whether the focus went straight from the `last` frame's field to another one, with text
/// input `active`. Remembers the focused one.
pub(super) fn goes_on(
    last: &mut Option<egui::Id>,
    focused: Option<egui::Id>,
    active: bool,
) -> bool {
    let before = std::mem::replace(last, focused);
    active && focused.is_some() && before.is_some() && before != focused
}

/// Puts the focused field's cursor behind its text, with nothing selected: Apple TV's keyboard
/// adds and deletes there.
pub(super) fn cursor_to_end(ctx: &egui::Context, text: &str) {
    if let Some(id) = ctx.memory(|memory| memory.focused())
        && let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id)
    {
        let end = egui::text::CCursor::new(text.chars().count());
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ctx, id);
    }
}

/// Starts text input for a field, whose text and name `tvos-keyboard-text.patch` shows.
unsafe fn start_field(window: *mut SDL_Window, field: &Field) {
    // SAFETY: `window` is live, and the strings outlive the calls, which copy them.
    unsafe {
        let props = SDL_CreateProperties();
        if let Ok(text) = std::ffi::CString::new(field.text.as_str()) {
            SDL_SetStringProperty(props, c"nightjar.textinput.text".as_ptr(), text.as_ptr());
        }
        let title = match &field.title {
            Some(title) => title.as_str(),
            None if field.password => crate::strings::tr("Password"),
            None => "",
        };
        if let Ok(title) = std::ffi::CString::new(title) {
            SDL_SetStringProperty(props, c"nightjar.textinput.title".as_ptr(), title.as_ptr());
        }
        if field.password {
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTINPUT_TYPE_NUMBER,
                i64::from(SDL_TEXTINPUT_TYPE_TEXT_PASSWORD_HIDDEN.0),
            );
        }
        SDL_StartTextInputWithProperties(window, props);
        SDL_DestroyProperties(props);
    }
}

/// Updates SDL3's text-input candidate rect and starts/stops text input on `window`.
/// `factor` turns egui points into window coordinates (see [`text_input_area`]). `field` is
/// the focused one, on an Apple TV. Returns whether text input started.
pub(super) unsafe fn sync_platform_text_input(
    window: *mut SDL_Window,
    ime_area: &mut Option<([i32; 4], i32)>,
    ime: Option<egui::output::IMEOutput>,
    factor: f32,
    field: Option<&Field>,
) -> bool {
    let area = ime.map(|ime| {
        let (key, cursor) = text_input_area(ime.rect, ime.cursor_rect, factor);
        let rect = SDL_Rect {
            x: key[0],
            y: key[1],
            w: key[2],
            h: key[3],
        };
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
            match field {
                Some(field) if wants_text => start_field(window, field),
                _ if wants_text => {
                    SDL_StartTextInput(window);
                }
                _ => {
                    SDL_StopTextInput(window);
                }
            }
            return wants_text;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};

    /// A field, and a number that is edited as text.
    fn fields(ui: &mut egui::Ui, name: &mut String, rate: &mut i32, password: bool) {
        let name_field = egui::TextEdit::singleline(name).id(egui::Id::unique("name"));
        ui.add(name_field.password(password));
        ui.push_id("rate", |ui| {
            let rate = ui.add(egui::DragValue::new(rate)).id;
            ui.data_mut(|data| data.insert_temp(egui::Id::NULL, rate));
        });
    }

    fn focus_rate(ctx: &egui::Context) {
        let rate = ctx.data(|data| data.get_temp::<egui::Id>(egui::Id::NULL));
        ctx.memory_mut(|memory| memory.request_focus(rate.expect("drawn before")));
    }

    fn frame(
        ctx: &egui::Context,
        name: &mut String,
        rate: &mut i32,
        password: bool,
    ) -> egui::PlatformOutput {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            fields(ui, name, rate, password);
        });
        output.textures_delta.clear();
        output.platform_output.clone()
    }

    #[test]
    fn the_focused_fields_text_is_known() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let (mut name, mut rate) = (String::from("living room"), 63);
        let mut full = |password| field(&ctx, &frame(&ctx, &mut name, &mut rate, password));
        let mut step = |password| full(password).map(|field| field.text);
        assert_eq!(step(false), None, "nothing has the focus");
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("name")));
        assert_eq!(step(false).as_deref(), Some("living room"));
        let dots = "\u{2022}".repeat("living room".len());
        assert_eq!(step(true), Some(dots), "a password stays here");
        // The number after it, which is edited as text.
        focus_rate(&ctx);
        step(false);
        step(false);
        assert_eq!(step(false).as_deref(), Some("63"));
    }

    #[test]
    fn the_next_field_starts_text_input_again() {
        let [pin, passphrase] = ["pin", "passphrase"].map(|name| Some(egui::Id::unique(name)));
        let mut last = None;
        assert!(!goes_on(&mut last, pin, false), "not started yet");
        assert!(!goes_on(&mut last, pin, true), "the same field");
        assert!(goes_on(&mut last, passphrase, true));
        assert!(!goes_on(&mut last, passphrase, true), "once");
        assert!(!goes_on(&mut last, None, true), "no field: it stops");
        assert!(!goes_on(&mut last, pin, false));
    }

    /// What is typed next goes behind the number, as Apple TV's keyboard shows it, and does not
    /// replace it.
    #[test]
    fn typing_goes_on_behind_the_text() {
        let ctx = egui::Context::default();
        let (mut name, mut rate) = (String::new(), 63);
        frame(&ctx, &mut name, &mut rate, false);
        focus_rate(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut name, &mut rate, false);
        }
        cursor_to_end(&ctx, "63");
        let input = egui::RawInput {
            events: vec![Event::Text("5".into())],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| fields(ui, &mut name, &mut rate, false));
        output.textures_delta.clear();
        assert_eq!(rate, 635);
    }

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
