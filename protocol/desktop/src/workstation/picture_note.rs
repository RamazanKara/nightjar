//! What the person reads while Work shows no picture: which side it fails on and what helps. And when
//! something they typed or clicked didn't reach the PC.

use nightjar_core::work_picture::NoPicture;
use nightjar_desktop_config::strings::en;
use nightjar_desktop_ui::ui::work::NO_WINDOW_OPEN;
use nightjar_policy::workstation::windows::LostInput;

const REFUSED: &str = en("Nightjar is trying to restore the picture from the second desktop.");
const USELESS_ANSWER: &str = en("Nightjar is asking the PC for another picture of the second desktop.");
const NOT_SHOWN: &str = en("This device can’t show the video from the second desktop.");
const NONE_CAME: &str = en("The second desktop is connected and waiting for video from the PC.");

pub const WINDOW_KEEPS_FAILING: &str =
    en("Nightjar is trying to restore one of your second desktop windows.");

const SOME_LOST: &str =
    en("Check the PC before continuing because it may have missed some typing or clicks.");
const CLICK_FIRST: &str = en("Click this window to send your typing to the PC.");

pub fn lost_input(lost: LostInput) -> &'static str {
    match lost {
        LostInput::Some => SOME_LOST,
        LostInput::UntilClick => CLICK_FIRST,
    }
}

pub fn words(why: NoPicture) -> &'static str {
    match why {
        NoPicture::Refused => REFUSED,
        NoPicture::UselessAnswer => USELESS_ANSWER,
        NoPicture::NotShown => NOT_SHOWN,
        NoPicture::NoneCame => NONE_CAME,
    }
}

/// Whether `notice` is one of these and goes away once a picture shows.
pub fn is_note(notice: &str) -> bool {
    [
        NO_WINDOW_OPEN,
        WINDOW_KEEPS_FAILING,
        REFUSED,
        USELESS_ANSWER,
        NOT_SHOWN,
        NONE_CAME,
    ]
    .contains(&notice)
}

const APPS_ONLY: &str = en(
    "Only approved apps are available. On your PC, allow the whole desktop in Second desktop → Device access.",
);

/// State belongs to one attachment and one visit to Full desktop. A refused
/// input binding alone must never put a warning over the picture.
#[derive(Default)]
pub(super) struct DesktopNotice {
    pressed: bool,
    ask_after: Option<std::time::Instant>,
    until: Option<std::time::Instant>,
}

impl DesktopNotice {
    pub(super) fn pressed(&mut self, now: std::time::Instant) {
        if self.until.is_none() {
            self.pressed = true;
            self.ask_after
                .get_or_insert(now + std::time::Duration::from_millis(400));
        }
    }

    pub(super) fn poll(
        &mut self,
        now: std::time::Instant,
        offered: bool,
        refused: bool,
    ) -> (bool, Option<&'static str>) {
        if !offered || !self.pressed {
            return (false, None);
        }
        if refused {
            let until = *self
                .until
                .get_or_insert_with(|| now + std::time::Duration::from_secs(8));
            self.ask_after = None;
            return (false, (now < until).then_some(APPS_ONLY));
        }
        let ask = self.ask_after.take_if(|when| *when <= now).is_some();
        (ask, None)
    }
}

#[test]
fn desktop_permission_only_after_a_press_and_a_refusal_once_per_view() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    let mut notice = DesktopNotice::default();
    assert_eq!(
        notice.poll(now, true, true),
        (false, None),
        "binding is not a press"
    );
    notice.pressed(now);
    assert_eq!(notice.poll(now, true, false), (false, None));
    assert_eq!(notice.poll(later, true, false), (true, None));
    assert_eq!(notice.poll(later, true, false), (false, None));
    assert_eq!(notice.poll(later, true, true), (false, Some(APPS_ONLY)));
    let expired = later + Duration::from_secs(8);
    notice.pressed(expired);
    assert_eq!(notice.poll(expired, true, true), (false, None));
    let mut older = DesktopNotice::default();
    older.pressed(now);
    assert_eq!(older.poll(later, false, true), (false, None));
}
