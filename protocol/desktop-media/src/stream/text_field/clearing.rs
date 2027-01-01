//! Apple TV: clears a password on the PC, which nobody can see or count here.
//!
//! Backspace and Delete both, as the PC's cursor may be anywhere in it. They go in portions, one
//! for each pass of the main loop, so they never fill the input queue. What is typed meanwhile
//! waits behind them. The rest is dropped as soon as another field has the focus.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rubylight_protocol::text_input::{InputType, NoticeKind, TextInputNotice};

use super::{TextField, secure};

const BACKSPACE: u16 = 0x08;
const ENTER: u16 = 0x0D;
const DELETE: u16 = 0x2E;

/// The presses of each of the two keys.
const EACH: usize = 64;
/// The most packets of one portion, two for a key. With as many still waiting in the queue, the next
/// portion waits too.
const PORTION: usize = 32;
/// How long after the keyboard closed its Done may still arrive. Back sends none.
const DONE_ARRIVES: Duration = Duration::from_millis(500);

/// What goes to the PC.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Out {
    /// A Windows key, down and up.
    Key(u16),
    Text(String),
}

/// A password that is being cleared, and what was typed since.
pub(super) struct Clearing {
    out: VecDeque<Out>,
    /// The player pressed Done: the rest goes out though the keyboard is closed.
    done: bool,
    /// When the keyboard closed.
    closed: Option<Instant>,
}

impl Clearing {
    pub(super) fn closed(mut self, now: Instant) -> Self {
        self.closed = Some(now);
        self
    }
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
            self.clearing = Some(Clearing {
                out: keys.into_iter().flatten().collect(),
                done: false,
                closed: None,
            });
        }
    }

    /// Puts what was typed behind a password that is still being cleared. Gives it back when it can
    /// go out at once.
    pub fn behind_clearing(&mut self, out: Out) -> Option<Out> {
        let Some(clearing) = &mut self.clearing else {
            return Some(out);
        };
        clearing.done |= out == Out::Key(ENTER);
        clearing.out.push_back(out);
        None
    }

    pub fn is_clearing(&self) -> bool {
        self.clearing.is_some()
    }

    /// Drops the rest unless the host still speaks of the same password field.
    pub(super) fn clearing_follows(&mut self, notice: &TextInputNotice) {
        let same = notice.input_type == InputType::Password
            && notice.element == self.opened_for
            && match notice.kind {
                NoticeKind::Lower => false,
                NoticeKind::Update => true,
                // Without a name it may be another one.
                NoticeKind::Raise => notice.element != 0,
            };
        if !same {
            self.clearing = None;
        }
    }

    /// The next portion, with `waiting` packets in the input queue. `takes`: the PC gets the input
    /// now; otherwise the rest is dropped.
    pub fn portion(&mut self, waiting: usize, takes: bool, now: Instant) -> Vec<Out> {
        let up = self.in_password();
        let mut portion = Vec::new();
        let Some(clearing) = &mut self.clearing else {
            return portion;
        };
        let goes = up || clearing.done;
        let may_come = clearing
            .closed
            .is_some_and(|at| now.duration_since(at) < DONE_ARRIVES);
        if !takes || !(goes || may_come) {
            self.clearing = None;
            return portion;
        }
        if goes && waiting < PORTION {
            let count = clearing.out.len().min(PORTION / 2);
            portion.extend(clearing.out.drain(..count));
            if clearing.out.is_empty() {
                self.clearing = None;
            }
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
        assert!(field.is_clearing());
        field
    }

    /// All that still goes out, in portions.
    fn rest(field: &mut TextField) -> Vec<Out> {
        let mut all = Vec::new();
        while field.is_clearing() {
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
            assert!(!field.is_clearing(), "{other:?}");
            // Also after Done.
            let mut field = clearing();
            field.behind_clearing(Out::Key(ENTER));
            field.left(false);
            field.notice_from_host(&other, false, true);
            assert!(!field.is_clearing(), "{other:?} after Done");
        }
        let mut field = clearing();
        assert!(field.portion(0, false, Instant::now()).is_empty());
        assert!(!field.is_clearing(), "the menu is open");
        let mut field = clearing();
        field.put_away();
        assert!(!field.is_clearing(), "the stream ends");
        let mut field = clearing();
        field.left(false);
        let later = Instant::now() + DONE_ARRIVES;
        assert!(field.portion(0, true, later).is_empty());
        assert!(!field.is_clearing(), "left with Back");
    }

    #[test]
    fn only_the_password_field_with_the_focus_is_cleared() {
        let mut field = clearing();
        field.notice(&password(NoticeKind::Update, 7), false);
        field.clear_password();
        assert!(!field.is_clearing(), "the keyboard is the last field's");
        let mut field = TextField::default();
        field.notice(&notice(NoticeKind::Raise, InputType::Text), false);
        field.started = field.focused;
        field.clear_password();
        assert!(!field.is_clearing(), "no password");
    }
}
