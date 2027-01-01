//! The TV's on-screen keyboard for Nightjar's text fields, as the desktop opens the system's
//! (`desktop/src/gui/ime.rs`): SDL-webOS shows it on `SDL_StartTextInput` and sends what is typed
//! as `SDL_TEXTINPUT`, its Backspace and Enter as keys.
//!
//! The remote's arrows pass over a text field as over any row, and the keyboard takes the arrows
//! while it is up, so it opens when a field is chosen: with OK or the pointer, or by coming up
//! focused (Add a PC). It closes when the field loses focus; closed on the TV with Back, OK on the
//! field opens it again.

use crate::sdl::Sdl;

#[derive(Default)]
pub struct Keyboard {
    /// The text field that had focus after the last frame.
    field: Option<egui::Id>,
    /// The keyboard was asked for and the TV has not closed it.
    shown: bool,
    /// The arrows moved the focus since the last frame.
    arrowed: bool,
    /// Where the pointer was released since the last frame.
    clicked: Option<egui::Pos2>,
    /// The OK press that opened the keyboard, whose release the interface must not get.
    ate_ok: bool,
    /// Where a key's own text sits in the frame's input, until SDL's text for the same press
    /// replaces it (SDL's knows the layout and Shift; the key's covers keys SDL gives none for).
    pending: Option<usize>,
}

impl Keyboard {
    /// A text field has focus: keys with text type it.
    pub fn typing(&self) -> bool {
        self.field.is_some()
    }

    /// The TV's keyboard is open for one of Nightjar's own text fields.
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn arrowed(&mut self) {
        self.arrowed = true;
    }

    pub fn clicked(&mut self, at: egui::Pos2) {
        self.clicked = Some(at);
    }

    /// OK on a focused field whose keyboard is down opens it, instead of reaching the field.
    pub fn open_on_ok(&mut self, sdl: &Sdl) -> bool {
        if self.field.is_none() || self.shown || !self.open(sdl) {
            return false;
        }
        self.ate_ok = true;
        true
    }

    /// The release of the OK press [`open_on_ok`](Self::open_on_ok) took.
    pub fn take_ok_release(&mut self) -> bool {
        std::mem::take(&mut self.ate_ok)
    }

    fn open(&mut self, sdl: &Sdl) -> bool {
        if !sdl.has_screen_keyboard() {
            return false;
        }
        sdl.start_text();
        self.shown = true;
        true
    }

    /// After a frame, with the text field that has focus now (egui's IME owner) and its place.
    pub fn after_frame(&mut self, sdl: &Sdl, focused: Option<(egui::Id, egui::Rect)>) {
        let field = focused.map(|(id, _)| id);
        let clicked = focused.zip(self.clicked).is_some_and(|((_, rect), at)| rect.contains(at));
        // Back on the TV closes the keyboard and turns SDL's text input off.
        if self.shown && !sdl.text_active() {
            self.shown = false;
        }
        match field {
            None if self.shown => {
                sdl.stop_text();
                self.shown = false;
            }
            Some(_) if !self.shown && ((field != self.field && !self.arrowed) || clicked) => {
                self.open(sdl);
            }
            _ => {}
        }
        self.field = field;
        self.arrowed = false;
        self.clicked = None;
    }

    /// A key's text was pushed at `at` in the frame's input.
    pub fn key_text(&mut self, at: usize) {
        self.pending = Some(at);
    }

    /// Consumes the pending key-text slot (called on `TEXTINPUT`, a new `KEYDOWN`, or at frame end
    /// when the input queue is drained — never on unrelated pointer/controller/sensor events).
    pub fn take_pending(&mut self) -> Option<usize> {
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_key_text_is_preserved_until_consumed() {
        let mut kb = Keyboard::default();
        kb.key_text(3);
        // Unrelated SDL events (e.g. pointer motion) do not call take_pending; arrowed/clicked do not clear it.
        kb.arrowed();
        kb.clicked(egui::pos2(10.0, 20.0));
        assert_eq!(kb.take_pending(), Some(3));
        assert_eq!(kb.take_pending(), None);
    }
}
