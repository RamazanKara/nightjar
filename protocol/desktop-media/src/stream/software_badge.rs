//! That a stream is decoded in software (`Notice::DecoderFallback`), said in two ways: for the
//! rest of the stream in the Control Center ("SW decode") and the statistics ("SW"), and for a few
//! seconds in a badge on the picture (`nightjar_desktop_ui::ui::stream_hud::sw_decode_badge`).
//! The badge shows whatever **Hide connection warnings** says, which is on by default: no stream
//! falls back without a word. Its seconds run only while somebody can see the window. The overlay
//! asks only for the badge on show, so once it is gone nothing is drawn over the picture for its
//! sake.

use super::macos_vt::VtAcceleration;
use super::*;

/// How long the badge stays: long enough to read its sentence in every language.
const SHOWN: Duration = Duration::from_secs(8);

#[derive(Debug, Default)]
pub(super) struct SoftwareDecoding {
    /// Why the stream is decoded in software, in the words of the latest notice.
    notice: Option<String>,
    /// The badge that is up; None while there is none.
    badge: Option<Badge>,
}

#[derive(Clone, Copy, Debug)]
enum Badge {
    /// Nobody has seen it yet, so its time has not begun.
    Unseen,
    /// It goes then.
    Until(Instant),
}

impl SoftwareDecoding {
    /// Decoding fell back to software, whether for the first time or again: the badge comes up
    /// for its whole time. Returns the toast that says so too, unless `warnings_hidden`.
    pub(super) fn began(&mut self, notice: String, warnings_hidden: bool) -> Option<String> {
        self.badge = Some(Badge::Unseen);
        self.notice = Some(notice.clone());
        (!warnings_hidden).then_some(notice)
    }

    /// One pass: the badge's time begins when it is `seen`, begins anew after the window was away,
    /// and once it is over the badge goes. True when it went just now, so the picture has to be
    /// drawn once more without it.
    fn follow(&mut self, seen: bool, now: Instant) -> bool {
        match self.badge {
            Some(_) if !seen => self.badge = Some(Badge::Unseen),
            Some(Badge::Unseen) => self.badge = Some(Badge::Until(now + SHOWN)),
            Some(Badge::Until(until)) if now >= until => {
                self.badge = None;
                return true;
            }
            _ => {}
        }
        false
    }

    /// What the badge says while it is up.
    fn badge(&self) -> Option<&str> {
        self.badge.and(self.notice.as_deref())
    }

    pub(super) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }
}

impl Streaming {
    /// Why the stream is decoded in software, for as long as it runs: for the statistics and the
    /// Control Center. What is drawn over the picture goes by `software_badge`.
    pub fn decoder_fallback_notice(&self) -> Option<&str> {
        self.software_decoding
            .notice()
            .filter(|_| self.software_notice_applies())
    }

    /// What the badge on the picture says, while it is up.
    pub fn software_badge(&self) -> Option<&str> {
        self.software_decoding
            .badge()
            .filter(|_| self.software_notice_applies())
    }

    fn software_notice_applies(&self) -> bool {
        matches!(
            lock(&self.shared.decoder).vt_acceleration,
            None | Some(VtAcceleration::Software)
        )
    }

    /// Once a pass of the stream's loop: takes the badge down when it is due, over a still
    /// picture too. `seen`: somebody can look at the window.
    pub fn follow_software_badge(&mut self, seen: bool) {
        if self.software_decoding.follow(seen, Instant::now()) {
            self.needs_redraw = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHY: &str = "Now decoding in software.";

    /// Fell back, and seen from `now` on.
    fn began(now: Instant) -> SoftwareDecoding {
        let mut decoding = SoftwareDecoding::default();
        decoding.began(WHY.into(), false);
        assert!(!decoding.follow(true, now));
        decoding
    }

    #[test]
    fn the_badge_shows_for_its_time_and_goes_once() {
        let start = Instant::now();
        let mut decoding = began(start);
        assert_eq!(decoding.badge(), Some(WHY));
        let last = start + SHOWN - Duration::from_millis(1);
        assert!(!decoding.follow(true, last));
        assert_eq!(decoding.badge(), Some(WHY), "until its time is over");
        assert!(decoding.follow(true, start + SHOWN), "redrawn without");
        assert_eq!(decoding.badge(), None);
        assert!(
            !decoding.follow(true, start + SHOWN * 2),
            "one redraw, not one for every pass"
        );
    }

    /// Fell back while the window was minimized: its seconds ran out before anyone saw it.
    #[test]
    fn the_time_begins_when_the_window_is_seen() {
        let start = Instant::now();
        let mut decoding = SoftwareDecoding::default();
        decoding.began(WHY.into(), true);
        for seconds in [0, 8, 600] {
            let now = start + Duration::from_secs(seconds);
            assert!(!decoding.follow(false, now), "nothing to draw");
            assert_eq!(decoding.badge(), Some(WHY), "after {seconds} s away");
        }
        let back = start + Duration::from_secs(601);
        assert!(!decoding.follow(true, back));
        let last = back + SHOWN - Duration::from_millis(1);
        assert!(!decoding.follow(true, last));
        assert_eq!(decoding.badge(), Some(WHY), "its whole time");
        assert!(decoding.follow(true, back + SHOWN));
        assert_eq!(decoding.badge(), None);
    }

    #[test]
    fn a_badge_cut_short_shows_again_and_one_that_is_gone_does_not() {
        let start = Instant::now();
        let mut decoding = began(start);
        decoding.follow(false, start + SHOWN / 2);
        let back = start + SHOWN * 3;
        assert!(!decoding.follow(true, back));
        assert!(!decoding.follow(true, back + SHOWN / 2));
        assert_eq!(decoding.badge(), Some(WHY));
        assert!(decoding.follow(true, back + SHOWN));
        decoding.follow(false, back + SHOWN * 2);
        assert!(!decoding.follow(true, back + SHOWN * 3));
        assert_eq!(decoding.badge(), None, "it was read");
    }

    #[test]
    fn the_statistics_say_it_for_the_rest_of_the_stream() {
        let start = Instant::now();
        let mut decoding = began(start);
        decoding.follow(true, start + SHOWN);
        assert_eq!(decoding.notice(), Some(WHY));
        assert_eq!(SoftwareDecoding::default().notice(), None);
    }

    /// The setting is on by default: with it a fallback would pass without a word.
    #[test]
    fn the_badge_shows_with_warnings_hidden_too() {
        let start = Instant::now();
        let mut decoding = SoftwareDecoding::default();
        assert_eq!(decoding.began(WHY.into(), true), None, "no toast");
        assert_eq!(decoding.badge(), Some(WHY), "from the first picture on");
        decoding.follow(true, start);
        assert!(!decoding.follow(true, start + SHOWN / 2), "as long as ever");
        assert!(decoding.follow(true, start + SHOWN));
        let toast = decoding.began(WHY.into(), false);
        assert_eq!(toast.as_deref(), Some(WHY));
    }

    #[test]
    fn a_later_fallback_brings_the_badge_back_for_its_whole_time() {
        let start = Instant::now();
        let mut decoding = began(start);
        decoding.follow(true, start + SHOWN);
        let later = start + Duration::from_secs(600);
        decoding.began("Again.".into(), true);
        decoding.follow(true, later);
        assert_eq!(decoding.badge(), Some("Again."));
        // Still up when the next one comes: that one's time counts.
        let next = later + SHOWN / 2;
        decoding.began(WHY.into(), true);
        decoding.follow(true, next);
        assert!(!decoding.follow(true, later + SHOWN));
        assert!(decoding.follow(true, next + SHOWN));
    }
}
