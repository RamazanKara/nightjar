//! Decide only whether a specific Auto budget fits. A radio gap, a slow
//! sender or a batch of packets delivered at once is not a capacity sample.
use rubylight_native_api::auto_rate_check::{MAX_LATE_US, Offer, WIRE};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Fits,
    Limited(u32),
}

impl Answer {
    pub fn covers(self, tested: u32, wanted: u32) -> bool {
        match self {
            Self::Fits => tested >= wanted,
            Self::Limited(_) => tested <= wanted,
        }
    }
}

#[derive(Default)]
struct Window {
    first: Option<(u32, u32, u32)>,
    last: (u32, u32, u32),
    packets: u32,
    distinct_ms: u32,
}

impl Window {
    fn record(&mut self, sequence: u32, sent: u32, arrived: u32) {
        let p = (sequence, sent, arrived);
        if self.first.is_none() || arrived / 1000 != self.last.2 / 1000 {
            self.distinct_ms += 1;
        }
        self.first.get_or_insert(p);
        self.last = p;
        self.packets += 1;
    }

    fn result(&self, wanted: u32) -> Option<Answer> {
        let (i, begin, first) = self.first?;
        let (j, end, last) = self.last;
        let span = last.checked_sub(first)?;
        // The edges must actually have been seen. Counting a sparse
        // partial window against the whole duration would include silence.
        if self.packets < 12 || self.distinct_ms < 7 || span < 36_000 {
            return None;
        }
        let kbps = (u64::from(self.packets - 1) * u64::from(WIRE * 8_000) / u64::from(span)) as u32;
        let total = j - i + 1;
        if kbps * 10 >= wanted * 9 && self.packets * 10 >= total * 9 {
            return Some(Answer::Fits);
        }
        let growing_queue = span > end.checked_sub(begin)? + 9_000;
        let losing_packets = self.packets * 5 < total * 4;
        (kbps * 4 < wanted * 3 && (growing_queue || losing_packets))
            .then_some(Answer::Limited(kbps))
    }
}

/// Two windows, at least 68 ms apart, both relative to the first arrival.
/// A launch can fit the shorter pair after two 60 ms round trips.
pub struct Observation {
    second_us: u32,
    previous: Option<u32>,
    invalid: bool,
    windows: [Window; 2],
}

impl Observation {
    pub fn new(launch: bool) -> Self {
        Self {
            second_us: if launch { 114_000 } else { 162_000 },
            previous: None,
            invalid: false,
            windows: Default::default(),
        }
    }

    pub fn duration_us(&self) -> u32 {
        self.second_us + 46_000
    }

    pub fn record(&mut self, offer: &Offer, sequence: u32, sent_us: u32, arrived_us: u32) {
        // Ignore duplicates. A reordered stream can still be healthy, so
        // never infer missing packets from its sequence numbers.
        if self.previous == Some(sequence) {
            return;
        }
        if sequence >= offer.packets()
            || self.previous.is_some_and(|last| sequence < last)
            || sent_us.abs_diff(offer.sent_us(sequence)) > MAX_LATE_US
            || self.previous.is_none() && sent_us > MAX_LATE_US
        {
            self.invalid = true;
            return;
        }
        self.previous = Some(sequence);
        if arrived_us < 46_000 {
            self.windows[0].record(sequence, sent_us, arrived_us);
        } else if (self.second_us..self.duration_us()).contains(&arrived_us) {
            self.windows[1].record(sequence, sent_us, arrived_us);
        }
    }

    pub fn answer(&self, wanted: u32) -> Option<Answer> {
        if self.invalid {
            return None;
        }
        match (
            self.windows[0].result(wanted)?,
            self.windows[1].result(wanted)?,
        ) {
            (Answer::Fits, Answer::Fits) => Some(Answer::Fits),
            (Answer::Limited(a), Answer::Limited(b)) if a.max(b) * 3 <= a.min(b) * 4 => {
                Some(Answer::Limited((a + b) / 2))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(
        rate: u32,
        launch: bool,
        gap: Option<u32>,
        lost: bool,
        stalled: bool,
    ) -> Option<Answer> {
        let offer = Offer {
            port: 47998,
            kbps: 28_284,
            ticket: "0".repeat(32),
        };
        let mut sample = Observation::new(launch);
        // An independent 40 ms tail-drop queue, one full datagram at a time.
        let mut ready = 0;
        let mut first = None;
        for i in 0..offer.packets() {
            let at = offer.sent_us(i);
            let send = if stalled && (65_000..75_000).contains(&at) {
                75_000
            } else {
                at
            };
            let finish = send.max(ready) + 9_600_000_u32.div_ceil(rate);
            if finish > send + 40_000 {
                continue;
            }
            ready = finish;
            let arrival = finish - *first.get_or_insert(finish);
            if gap.is_some_and(|begin| (begin..begin + 60_000).contains(&arrival))
                || lost && i % 100 == 13
            {
                continue;
            }
            sample.record(&offer, i, send, arrival);
        }
        sample.answer(offer.kbps)
    }

    #[test]
    fn both_windows_must_show_persistent_overload() {
        for launch in [true, false] {
            for rate in [9_000, 15_000, 30_000, 50_000] {
                for lost in [false, true] {
                    let result = feed(rate, launch, None, lost, false);
                    if rate < 28_284 {
                        let Some(Answer::Limited(kbps)) = result else {
                            panic!("{rate} {result:?}")
                        };
                        assert!(kbps.abs_diff(rate) < rate / 20);
                    } else {
                        assert_eq!(result, Some(Answer::Fits));
                        for gap in (0..220_000).step_by(5_000) {
                            assert!(!matches!(
                                feed(rate, launch, Some(gap), lost, false),
                                Some(Answer::Limited(_))
                            ));
                        }
                    }
                }
                assert_eq!(feed(rate, launch, None, false, true), None);
            }
        }
    }

    #[test]
    fn a_single_delivery_batch_or_reordered_sample_cannot_authorize_a_cut() {
        let offer = Offer {
            port: 47998,
            kbps: 28_284,
            ticket: "0".repeat(32),
        };
        for reversed in [false, true] {
            let mut sample = Observation::new(true);
            for i in 0..140 {
                let seq = if reversed && i == 90 { 86 } else { i };
                let received = if reversed {
                    i * 1200
                } else {
                    (i / 20) * 24_000
                };
                sample.record(&offer, seq, offer.sent_us(seq), received);
            }
            assert_eq!(sample.answer(offer.kbps), None);
        }
    }
}
