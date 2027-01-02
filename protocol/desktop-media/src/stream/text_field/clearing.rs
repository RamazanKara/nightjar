//! Apple TV: clears a password on the PC, which nobody can see or count here.
//!
//! Backspace and Delete both, as the PC's cursor may be anywhere in it. They go in portions, one
//! for each pass of the main loop, so they never fill the input queue. What is typed meanwhile
//! waits behind them, the remote's keys too. The rest is dropped as soon as another field has the
//! focus.

use std::time::Instant;

use rubylight_protocol::text_input::{InputType, NoticeKind, TextInputNotice};

use super::{DONE_ARRIVES, TextField, secure};

const BACKSPACE: u16 = 0x08;
pub(super) const ENTER: u16 = 0x0D;
const DELETE: u16 = 0x2E;

/// The presses of each of the two keys.
const EACH: usize = 64;
/// The most packets of one portion, two for a key. With as many still waiting in the queue, the next
/// portion waits too.
const PORTION: usize = 32;
/// What goes to the PC.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Out {
    /// A Windows key, down and up.
    Key(u16),
    /// A cursor-positioning key for a clicked field; dropped on focus change or dismissal.
    Cursor(u16),
    Text(String),
    /// Keys of something else than tvOS's keyboard, as [`super::super::Streaming::send_pc_keys`]
    /// takes them.
    Keys(Vec<(u16, bool, u8, u8)>),
}

impl Out {
    fn packets(&self) -> usize {
        match self {
            Self::Key(_) | Self::Cursor(_) => 2,
            Self::Text(_) => 1,
            Self::Keys(events) => events.len(),
        }
    }
}

/// A password that is being cleared. Its keys and what was typed since are in [`TextField::out`].
pub(super) struct Clearing {
    /// The player pressed Done: the rest goes out though the keyboard is closed.
    done: bool,
}

impl TextField {
    /// Whether the keyboard is up for the password field that has the focus on the PC.
    fn in_password(&self) -> bool {
        self.started.is_some_and(secure)
            && self.focused.is_some_and(secure)
            && self.element == self.opened_for
    }

    /// Delete in a password field that shows nothing. Held down, it does not start over.
    pub fn clear_password(&mut self) {
        if self.in_password() && self.clearing.is_none() {
            let keys = [BACKSPACE, DELETE].map(|key| std::iter::repeat_n(Out::Key(key), EACH));
            self.out.extend(keys.into_iter().flatten());
            self.clearing = Some(Clearing { done: false });
        }
    }

    /// Puts `out` behind what still waits. Gives it back when it can go out at once.
    pub fn behind_clearing(&mut self, out: Out) -> Option<Out> {
        if !self.is_sending() {
            return Some(out);
        }
        if let Some(clearing) = &mut self.clearing {
            clearing.done |= out == Out::Key(ENTER);
        }
        self.out.push_back(out);
        None
    }

    /// Whether something waits for its portion.
    pub fn is_sending(&self) -> bool {
        self.clearing.is_some() || !self.out.is_empty()
    }

    /// The password is not cleared any further, and what was typed for it is dropped. The other keys
    /// were not for the field: they still go.
    pub(super) fn drop_clearing(&mut self) {
        self.clearing = None;
        self.out.retain(|out| matches!(out, Out::Keys(_) | Out::Cursor(_)));
    }

    /// Stops moving the cursor for a clicked field once focus leaves, changes, or reaches the end.
    pub(super) fn drop_cursor(&mut self) {
        self.out.retain(|out| !matches!(out, Out::Cursor(_)));
    }

    /// All keys were let go of: a press that still waits would be held for good.
    pub fn forget_keys(&mut self) {
        self.out
            .retain(|out| !matches!(out, Out::Keys(_) | Out::Cursor(_)));
    }

    /// Drops the rest, and a Done to come, unless the host still speaks of the same field.
    pub(super) fn clearing_follows(&mut self, notice: &TextInputNotice) {
        let same = notice.element == self.opened_for
            && match notice.kind {
                NoticeKind::Lower => false,
                NoticeKind::Update => true,
                // Without a name it may be another one.
                NoticeKind::Raise => notice.element != 0,
            };
        if !same {
            self.closed = None;
        }
        if !same || notice.input_type != InputType::Password {
            self.drop_clearing();
        }
    }

    /// The next portion, with `waiting` packets in the input queue. `takes`: the PC gets the input
    /// now; otherwise the rest is dropped.
    pub fn portion(&mut self, waiting: usize, takes: bool, now: Instant) -> Vec<Out> {
        if !takes {
            self.clearing = None;
            self.out.clear();
        }
        if let Some(clearing) = &self.clearing
            && !self.in_password()
            && !clearing.done
        {
            let done_may_come = self
                .closed
                .is_some_and(|at| now.duration_since(at) < DONE_ARRIVES);
            if done_may_come {
                return Vec::new();
            }
            self.drop_clearing();
        }
        let mut portion = Vec::new();
        if waiting < PORTION {
            let mut packets = 0;
            while let Some(out) = self.out.front() {
                packets += out.packets();
                if packets > PORTION && !portion.is_empty() {
                    break;
                }
                portion.extend(self.out.pop_front());
            }
        }
        if self.out.is_empty() {
            self.clearing = None;
        }
        portion
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::notice;
    use super::*;

    fn password(kind: NoticeKind, element: u32) -> TextInputNotice {
        TextInputNotice {
            element,
            ..notice(kind, InputType::Password)
        }
    }

    /// The keyboard is up for a password field, and Delete was pressed in it.
    fn clearing() -> TextField {
        let mut field = TextField::default();
        field.notice(&password(NoticeKind::Raise, 5), false);
        (field.started, field.opened_for) = (field.focused, 5);
        field.left(true);
        field.clear_password();
        assert!(field.is_sending());
        field
    }

    /// All that still goes out, in portions.
    fn rest(field: &mut TextField) -> Vec<Out> {
        let mut all = Vec::new();
        while field.is_sending() {
            let portion = field.portion(0, true, Instant::now());
            assert!(!portion.is_empty() && portion.len() <= 16);
            all.extend(portion);
        }
        all
    }

    fn cleared() -> Vec<Out> {
        let mut keys = vec![Out::Key(BACKSPACE); EACH];
        keys.extend(vec![Out::Key(DELETE); EACH]);
        keys
    }

    #[test]
    fn a_password_is_cleared_in_portions_that_leave_the_queue_room() {
        let mut field = clearing();
        assert!(field.portion(PORTION, true, Instant::now()).is_empty());
        assert_eq!(field.portion(0, true, Instant::now()).len(), 16);
        field.clear_password();
        field.notice(&password(NoticeKind::Update, 5), false);
        assert_eq!(rest(&mut field), cleared()[16..], "held down, once");
    }

    #[test]
    fn what_is_typed_and_done_wait_for_the_rest() {
        let mut field = clearing();
        let (text, done) = (Out::Text("new".into()), Out::Key(ENTER));
        assert_eq!(field.behind_clearing(text.clone()), None);
        // Back or Done: the keyboard is gone, and nothing goes until Done is here.
        field.left(false);
        assert!(!field.in_password());
        assert!(field.portion(0, true, Instant::now()).is_empty());
        assert_eq!(field.behind_clearing(done.clone()), None);
        let mut all = cleared();
        all.extend([text, done.clone()]);
        assert_eq!(rest(&mut field), all);
        assert_eq!(field.behind_clearing(done.clone()), Some(done), "at once");
    }

    #[test]
    fn the_rest_is_dropped_when_the_field_or_the_keyboard_is_gone() {
        for other in [
            password(NoticeKind::Lower, 5),
            password(NoticeKind::Update, 7),
            password(NoticeKind::Raise, 7),
            TextInputNotice {
                element: 5,
                ..notice(NoticeKind::Update, InputType::Text)
            },
        ] {
            let mut field = clearing();
            field.notice(&other, false);
            assert!(!field.is_sending(), "{other:?}");
            // Also after Done.
            let mut field = clearing();
            field.behind_clearing(Out::Key(ENTER));
            field.left(false);
            field.notice_from_host(&other, false, true);
            assert!(!field.is_sending(), "{other:?} after Done");
        }
        let mut field = clearing();
        assert!(field.portion(0, false, Instant::now()).is_empty());
        assert!(!field.is_sending(), "the menu is open");
        let mut field = clearing();
        field.put_away();
        assert!(!field.is_sending(), "the stream ends");
        let mut field = clearing();
        field.left(false);
        let later = Instant::now() + DONE_ARRIVES;
        assert!(field.portion(0, true, later).is_empty());
        assert!(!field.is_sending(), "left with Back");
    }

    /// The press goes out with a portion, and the menu opens before its release does.
    #[test]
    fn a_key_whose_release_still_waited_is_known_to_be_down() {
        const DOWN: u16 = 0x28;
        let mut field = TextField::default();
        let typed = std::iter::repeat_n(Out::Text("a".into()), PORTION - 1);
        field.out.extend(typed);
        for down in [true, false] {
            let waits = field.behind_clearing(Out::Keys(vec![(DOWN, down, 0, 0)]));
            assert_eq!(waits, None);
        }
        let mut keys_down = std::collections::HashSet::new();
        let mut queue = nightjar_core::input::InputQueue::new(&Default::default());
        for out in field.portion(0, true, Instant::now()) {
            if let Out::Keys(events) = out {
                super::super::super::controls::send_keys(&mut keys_down, &events, &mut queue);
            }
        }
        assert!(field.is_sending(), "the release waits");
        field.forget_keys();
        assert!(!field.is_sending());
        assert!(keys_down.contains(&DOWN), "raise_all_keys lets go of it");
    }

    #[test]
    fn the_remotes_keys_wait_for_the_password_and_outlive_it() {
        const DOWN: u16 = 0x28;
        let keys = || Out::Keys(vec![(DOWN, true, 0, 0), (DOWN, false, 0, 0)]);
        let done = || {
            let mut field = clearing();
            field.behind_clearing(Out::Text("new".into()));
            field.left(false);
            field.behind_clearing(Out::Key(ENTER));
            field.portion(0, true, Instant::now());
            assert_eq!(field.behind_clearing(keys()), None, "not ahead of Done");
            field
        };
        let all = rest(&mut done());
        assert_eq!(all[all.len() - 2..], [Out::Key(ENTER), keys()]);
        // The focus moves on: nothing of the password, but the key still goes.
        let mut field = done();
        field.notice(&password(NoticeKind::Update, 7), false);
        assert_eq!(field.behind_clearing(keys()), None, "in order");
        assert_eq!(rest(&mut field), [keys(), keys()]);
        assert_eq!(field.behind_clearing(keys()), Some(keys()));
        // All keys were let go of, as the menu opens.
        let mut field = done();
        field.forget_keys();
        assert!(!rest(&mut field).contains(&keys()));
    }

    #[test]
    fn only_the_password_field_with_the_focus_is_cleared() {
        let mut field = clearing();
        field.notice(&password(NoticeKind::Update, 7), false);
        field.clear_password();
        assert!(!field.is_sending(), "the keyboard is the last field's");
        let mut field = TextField::default();
        field.notice(&notice(NoticeKind::Raise, InputType::Text), false);
        field.started = field.focused;
        field.clear_password();
        assert!(!field.is_sending(), "no password");
    }
}
