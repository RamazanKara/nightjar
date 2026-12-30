//! Judge a measured change from the tips book without saving another session history.
use super::*;
use rubylight_native_api::advice::{self, Book, MIN_SECONDS};

fn matches(setup: &advice::Setup, s: Stream) -> bool {
    let m = s.path.mode;
    let codec = match m.codec {
        Codec::Auto => return false,
        Codec::H264 => advice::Codec::H264,
        Codec::Hevc => advice::Codec::Hevc,
        Codec::Av1 => advice::Codec::Av1,
    };
    (
        setup.codec,
        setup.width,
        setup.height,
        setup.fps,
        setup.bitrate_kbps,
    ) == (codec, m.width, m.height, m.fps, s.kbps)
}

impl Applied {
    /// Output and pacing variation are not in the book. Judge those only from
    /// platform timing summaries. Never count unrelated or manually changed play.
    pub fn from_history(&self, book: &Book, now: u64) -> Outcome {
        let Some(last) = book.records().last() else {
            return Outcome::Tie;
        };
        if last.place.peer.is_empty()
            || last.place.network.is_empty()
            || last.own_settings
            || last.seconds < MIN_SECONDS
            || !fresh(now, last.ended, 60)
            || !matches(&last.setup, self.stream)
            || self
                .rows
                .iter()
                .any(|r| matches!(r, Row::Output | Row::Pacing))
        {
            return Outcome::Tie;
        }
        let Some(old) = book.records().iter().rev().skip(1).find(|r| {
            !r.own_settings
                && r.seconds >= MIN_SECONDS
                && r.place.matches(&last.place)
                && r.settings == last.settings
                && r.setup.hdr == last.setup.hdr
                && r.setup.pacing == last.setup.pacing
                && r.shown_at == last.shown_at
                && fresh(last.ended, r.ended, 7 * 86400)
                && matches(&r.setup, self.baseline)
        }) else {
            return Outcome::Tie;
        };
        match (
            old.uneven,
            last.uneven,
            old.lossy,
            last.lossy,
            old.shown_ms,
            last.shown_ms,
        ) {
            (Some(a), Some(b), Some(c), Some(d), Some(x), Some(y))
                if x.is_finite() && y.is_finite() =>
            {
                if b > a.saturating_add(20) || d > c.saturating_add(20) || y > x + 5.0 {
                    Outcome::Regression
                } else if b > a || d > c || y > x + 2.0 {
                    Outcome::Loss
                } else if y + 2.0 <= x || a > b.saturating_add(10) || c > d.saturating_add(10) {
                    Outcome::Win
                } else {
                    Outcome::Tie
                }
            }
            _ => Outcome::Tie,
        }
    }
}
