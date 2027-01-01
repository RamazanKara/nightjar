//! Why Work shows no picture: the PC refused it, its answer was no use here, this device can't show
//! it, or none came in time. Desktop and Android decide it here and only word it.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// How long a picture may take once the PC has agreed. A slow PC sets up its encoder first.
const PICTURE_DUE: Duration = Duration::from_secs(10);
/// How long a picture that arrived may take to show.
const SHOW_DUE: Duration = Duration::from_secs(2);
/// After an answer that failed, a last picture this old no longer counts as going on: the PC doesn't
/// say when it stops the layout before.
const GOES_ON: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoPicture {
    /// The PC refused.
    Refused,
    /// The PC agreed, but its answer couldn't be used here.
    UselessAnswer,
    /// Pictures arrive, and this device doesn't get them on the screen.
    NotShown,
    /// The PC agreed, and no picture came.
    NoneCame,
}

impl NoPicture {
    /// For the log.
    pub fn line(self) -> &'static str {
        match self {
            Self::Refused => "the PC refused to show it",
            Self::UselessAnswer => "the PC's answer can't be used here",
            Self::NotShown => "pictures arrive from the PC, but none shows here",
            Self::NoneCame => "the PC agreed, but no picture arrives",
        }
    }
}

/// Follows Work from the PC's answer to the first picture on the screen.
#[derive(Debug, Default)]
pub struct PictureWatch {
    /// Since when a picture is due.
    due: Option<Instant>,
    /// When the first one arrived that nothing on the screen followed yet.
    arrived: Option<Instant>,
    /// When the last one showed.
    shown: Option<Instant>,
    why: Option<NoPicture>,
    /// The last picture came as it should, so the next layouts are no news.
    settled: bool,
    /// When [`Self::overdue`] looked last.
    looked: Option<Instant>,
}

impl PictureWatch {
    /// Why no picture shows. After an answer that failed, the picture of the layout before it may
    /// still go on.
    pub fn why(&self) -> Option<NoPicture> {
        self.why
    }

    /// Whether [`Self::why`] is about the PC's last answer.
    pub fn answer_failed(&self) -> bool {
        matches!(
            self.why,
            Some(NoPicture::Refused | NoPicture::UselessAnswer)
        )
    }

    /// Whether the picture of the layout before an answer that failed still goes on.
    pub fn old_one_goes_on(&self, now: Instant) -> bool {
        self.answer_failed()
            && self
                .shown
                .is_some_and(|at| now.saturating_duration_since(at) < GOES_ON)
    }

    pub fn is_due(&self) -> bool {
        self.due.is_some()
    }

    /// The PC refused again and again, or its answer was no use. True if that is news.
    pub fn failed(&mut self, why: NoPicture) -> bool {
        let news = self.why != Some(why);
        self.no_window();
        self.settled = false;
        self.why = Some(why);
        news
    }

    /// The PC agreed, so a picture is due. While none shows, another layout doesn't start the wait
    /// over. True if it is news.
    pub fn agreed(&mut self, now: Instant) -> bool {
        self.due.get_or_insert(now);
        let news = self.answer_failed() || !self.settled;
        if self.answer_failed() {
            self.why = None;
        }
        news
    }

    /// No picture is due while Work has no window.
    pub fn no_window(&mut self) {
        self.due = None;
        self.arrived = None;
        self.why = None;
    }

    /// A whole picture arrived from the PC.
    pub fn arrived(&mut self, now: Instant) {
        self.arrived.get_or_insert(now);
    }

    /// A picture shows. Tells how long it took if that is news.
    pub fn shown(&mut self, now: Instant) -> Option<Duration> {
        let due = self.due.take();
        self.arrived = None;
        self.shown = Some(now);
        if !self.answer_failed() {
            self.why = None;
        }
        let news = !std::mem::replace(&mut self.settled, true);
        due.filter(|_| news)
            .map(|since| now.saturating_duration_since(since))
    }

    /// Whether a picture is overdue, and why, if that is news. `visible` is false while no window
    /// could show one anyway. Ask often: a long gap means that this device slept or Work was
    /// paused, and starts the wait over.
    pub fn overdue(&mut self, now: Instant, visible: bool) -> Option<NoPicture> {
        let paused = self
            .looked
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) > SHOW_DUE);
        let since = self.due.as_mut()?;
        if !visible || paused {
            *since = now;
            self.arrived = None;
            return None;
        }
        if now.saturating_duration_since(*since) < PICTURE_DUE {
            return None;
        }
        let why = match self.arrived {
            Some(at) if now.saturating_duration_since(at) < SHOW_DUE => return None,
            Some(_) => NoPicture::NotShown,
            None => NoPicture::NoneCame,
        };
        self.settled = false;
        (self.why.replace(why) != Some(why)).then_some(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: Duration = Duration::from_millis(500);

    /// Looks every half second from `from` on, for `time`. Returns each verdict that was news.
    fn look(
        watch: &mut PictureWatch,
        from: Instant,
        time: Duration,
        visible: bool,
    ) -> Vec<(Duration, NoPicture)> {
        let mut news = Vec::new();
        let mut waited = Duration::ZERO;
        while waited <= time {
            news.extend(
                watch
                    .overdue(from + waited, visible)
                    .map(|why| (waited, why)),
            );
            waited += LOOK;
        }
        news
    }

    #[test]
    fn a_picture_that_stays_away_is_named_once_and_by_the_side_at_fault() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut watch = PictureWatch::default();
        assert_eq!(
            look(&mut watch, start, second * 60, true),
            [],
            "none is due"
        );
        let start = start + second * 60;
        assert!(watch.agreed(start));
        // A hidden window shows nothing, so the wait starts when it is back.
        assert_eq!(look(&mut watch, start, second * 30, false), []);
        let start = start + second * 30;
        let none_came = [(PICTURE_DUE, NoPicture::NoneCame)];
        assert_eq!(look(&mut watch, start, second * 30, true), none_came);
        assert_eq!(watch.why(), Some(NoPicture::NoneCame));
        // One arrives after all. It gets a moment before this device is at fault.
        let start = start + second * 30;
        watch.arrived(start);
        let not_shown = [(SHOW_DUE, NoPicture::NotShown)];
        assert_eq!(look(&mut watch, start, second * 30, true), not_shown);
        assert!(watch.shown(start + second * 30).is_some());
        assert_eq!((watch.why(), watch.is_due()), (None, false));
    }

    #[test]
    fn a_device_that_slept_waits_anew() {
        let start = Instant::now();
        let mut watch = PictureWatch::default();
        watch.agreed(start);
        assert_eq!(watch.overdue(start, true), None);
        let awake = start + PICTURE_DUE * 60;
        let none_came = [(PICTURE_DUE, NoPicture::NoneCame)];
        assert_eq!(look(&mut watch, awake, PICTURE_DUE * 2, true), none_came);
    }

    #[test]
    fn a_new_layout_after_every_bad_picture_does_not_put_the_verdict_off() {
        let start = Instant::now();
        let mut watch = PictureWatch::default();
        for second in 0..10 {
            let now = start + Duration::from_secs(second);
            assert!(watch.agreed(now));
            watch.arrived(now);
            assert_eq!(watch.overdue(now, true), None);
        }
        let now = start + PICTURE_DUE;
        assert_eq!(watch.overdue(now, true), Some(NoPicture::NotShown));
        watch.agreed(now);
        assert_eq!(
            watch.why(),
            Some(NoPicture::NotShown),
            "a yes shows nothing"
        );
    }

    #[test]
    fn a_refusal_stands_until_the_pc_agrees() {
        let start = Instant::now();
        let long = PICTURE_DUE * 2;
        let mut watch = PictureWatch::default();
        assert!(watch.failed(NoPicture::Refused) && !watch.failed(NoPicture::Refused));
        assert_eq!(look(&mut watch, start, long, true), []);
        assert!(watch.failed(NoPicture::UselessAnswer));
        assert!(watch.agreed(start));
        assert_eq!(watch.why(), None);
        assert!(watch.shown(start).is_some());
        // From here on it is everyday business, until something fails again.
        assert!(!watch.agreed(start));
        assert_eq!(watch.shown(start), None);
        assert!(watch.failed(NoPicture::Refused));
        // The picture from before goes on. That is no yes to the new layout.
        assert_eq!(watch.shown(start), None);
        assert_eq!(watch.why(), Some(NoPicture::Refused));
        assert!(watch.old_one_goes_on(start + GOES_ON / 2));
        // Then it stands still. Nobody says whether the PC still sends it.
        assert!(!watch.old_one_goes_on(start + GOES_ON));
        assert!(!watch.failed(NoPicture::Refused), "said once");
        assert!(watch.agreed(start));
        watch.no_window();
        assert_eq!(look(&mut watch, start + long, long, true), []);
    }
}
