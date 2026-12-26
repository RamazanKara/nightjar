//! When the TV's keyboard opens and closes by itself during a stream: with the text field that has
//! the focus on the PC (control message 0x553B), as on the other clients.

use rubylight_protocol::text_input::{NoticeKind, TextInputRequest};

/// What to do with the TV's keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Open,
    Close,
}

/// Raises and lowers only: nothing here shows the text around the cursor.
pub const REQUEST: TextInputRequest = TextInputRequest {
    notices: true,
    surrounding_text: false,
    element_ids: false,
    field_rect: false,
    max_text: 0,
};

/// Why a stream does not follow the PC's text fields; None when it does.
pub fn refusal(wanted: bool, host_reports: bool, tv_keyboard: bool) -> Option<&'static str> {
    if !wanted {
        Some("off in the settings")
    } else if !host_reports {
        Some("the PC does not report them")
    } else if !tv_keyboard {
        Some("this TV has no on-screen keyboard")
    } else {
        None
    }
}

/// Knows which keyboard it opened itself: one the player opened is theirs to close.
#[derive(Default)]
pub struct TextFollow {
    opened: bool,
}

impl TextFollow {
    /// The player opened the keyboard, which makes it theirs, also where this had one up before.
    pub fn opened_by_hand(&mut self) {
        self.opened = false;
    }

    /// `up`: the keyboard is up now. `busy`: it would be in the way, over a game played with a
    /// controller, for somebody typing on a real keyboard, or behind the Control Center.
    ///
    /// Only a field that gains the focus opens it. A keyboard closed with Back stays closed while
    /// that field changes, and the next field opens it again.
    pub fn notice(&mut self, kind: NoticeKind, up: bool, busy: bool) -> Option<Step> {
        let ours = std::mem::take(&mut self.opened) && up;
        match kind {
            NoticeKind::Lower => ours.then_some(Step::Close),
            NoticeKind::Raise if !up && !busy => {
                self.opened = true;
                Some(Step::Open)
            }
            NoticeKind::Raise | NoticeKind::Update => {
                self.opened = ours;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NoticeKind::{Lower, Raise, Update};

    #[test]
    fn the_keyboard_comes_and_goes_with_the_field() {
        let mut follow = TextFollow::default();
        assert_eq!(follow.notice(Lower, false, false), None);
        assert_eq!(follow.notice(Raise, false, false), Some(Step::Open));
        assert_eq!(follow.notice(Update, true, false), None);
        // From one field to the next it stays up.
        assert_eq!(follow.notice(Raise, true, false), None);
        assert_eq!(follow.notice(Lower, true, false), Some(Step::Close));
        assert_eq!(follow.notice(Lower, false, false), None);
    }

    #[test]
    fn a_keyboard_closed_with_back_stays_closed_for_its_field() {
        let mut follow = TextFollow::default();
        assert_eq!(follow.notice(Raise, false, false), Some(Step::Open));
        assert_eq!(follow.notice(Update, false, false), None);
        assert_eq!(follow.notice(Lower, false, false), None);
        assert_eq!(follow.notice(Raise, false, false), Some(Step::Open));
    }

    #[test]
    fn it_never_closes_the_players_own_keyboard() {
        let mut follow = TextFollow::default();
        assert_eq!(follow.notice(Raise, true, false), None);
        assert_eq!(follow.notice(Lower, true, false), None);
        // Opened here, closed by the player and opened again by hand, with no notice in between.
        assert_eq!(follow.notice(Raise, false, false), Some(Step::Open));
        follow.opened_by_hand();
        assert_eq!(follow.notice(Lower, true, false), None);
    }

    #[test]
    fn it_stays_down_while_it_would_be_in_the_way() {
        let mut follow = TextFollow::default();
        assert_eq!(follow.notice(Raise, false, true), None);
        assert_eq!(
            follow.notice(Update, false, false),
            None,
            "nor later for that field"
        );
        assert_eq!(follow.notice(Raise, false, false), Some(Step::Open));
        // Going busy does not keep it up.
        assert_eq!(follow.notice(Lower, true, true), Some(Step::Close));
    }

    #[test]
    fn a_stream_that_does_not_follow_says_why() {
        assert_eq!(refusal(true, true, true), None);
        for (wanted, host, tv) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
        ] {
            assert!(refusal(wanted, host, tv).is_some());
        }
        const { assert!(REQUEST.notices && !REQUEST.surrounding_text) }
    }
}
