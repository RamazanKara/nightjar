//! A short A/B test for paths which swallow full-size video datagrams.
//! Compare moving video at similar exposure. A faster retry can still prove an improvement.
use super::{Diagnosis, Finding, Report, RootCause, Stage};
use serde::Serialize;
use std::collections::VecDeque;

pub const SMALL: i32 = 1200;
const TICKS: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Offer,
    Watching,
    Helped,
    Saved,
    NoBetter,
    Inconclusive,
}

/// Never compete with a stronger diagnosis, channel scans or Wi-Fi sleep batching.
pub fn eligible(d: &Diagnosis, r: &Report, wireless: bool) -> bool {
    d.cause == RootCause::NetworkJitter
        && d.stage == Stage::Network
        && r.recent
        && r.channel_scan.is_none()
        && r.stall_period_ms == 0
        && r.findings.contains(&Finding::Network)
        && !r.findings.iter().any(|f| {
            matches!(
                f,
                Finding::Host | Finding::Decoder | Finding::Heat | Finding::Periodic
            ) || wireless && *f == Finding::Bursts
        })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Tick {
    pub ms: u32,
    pub kbps: u32,
    pub completed: u32,
    pub lost: u32,
    pub decoder_drops: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Window(VecDeque<Tick>);

#[derive(Clone, Copy, Debug, Default)]
pub struct Evidence {
    ms: u64,
    lost: u64,
    sent: u64,
    kbps: u64,
    bursts: u32,
}

impl Window {
    pub fn push(&mut self, t: Tick) {
        if !(600..=1600).contains(&t.ms) || t.completed < 10 || t.kbps == 0 || t.decoder_drops > 0 {
            self.0.clear();
            return;
        }
        if self.0.len() == TICKS {
            self.0.pop_front();
        }
        self.0.push_back(t);
    }

    pub fn evidence(&self) -> Option<Evidence> {
        if self.0.len() != TICKS {
            return None;
        }
        let mut e = Evidence::default();
        let mut was_loss = false;
        for t in &self.0 {
            e.ms += u64::from(t.ms);
            e.sent += u64::from(t.completed) + u64::from(t.lost);
            e.lost += u64::from(t.lost);
            e.kbps += u64::from(t.kbps);
            if t.lost > 0 && !was_loss {
                e.bursts += 1;
            }
            was_loss = t.lost > 0;
        }
        e.kbps /= TICKS as u64;
        self.0
            .iter()
            .all(|t| similar(u64::from(t.kbps), e.kbps, 15))
            .then_some(e)
    }
}

fn similar(a: u64, b: u64, tolerance: u64) -> bool {
    a.abs_diff(b) * 100 <= b * tolerance
}

impl Evidence {
    pub fn repeated_loss(self) -> bool {
        self.bursts >= 2 && self.lost >= 8 && self.lost * 100 >= self.sent
    }

    pub fn compare(self, after: Self) -> Status {
        if !self.repeated_loss()
            || !similar(after.ms, self.ms, 15)
            || after.kbps * 100 < self.kbps * 85
            || !similar(after.sent, self.sent, 25)
        {
            Status::Inconclusive
        } else if (after.lost as u128) * 2 * (self.sent as u128)
            <= (self.lost as u128) * (after.sent as u128)
        {
            Status::Helped
        } else if similar(after.kbps, self.kbps, 15) {
            Status::NoBetter
        } else {
            // The higher rate alone could account for the remaining loss.
            Status::Inconclusive
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(drops: u32, kbps: u32, ms: u32) -> Evidence {
        let mut w = Window::default();
        for n in 0..TICKS {
            let lost = if n == 2 || n == 10 { drops } else { 0 };
            w.push(Tick {
                ms,
                kbps,
                completed: 60 - lost,
                lost,
                decoder_drops: 0,
            });
        }
        w.evidence().unwrap()
    }
    #[test]
    fn compares_repeated_network_loss_only_at_similar_exposure() {
        let before = run(18, 20000, 1000);
        assert!(before.repeated_loss());
        assert!(!run(1, 20000, 1000).repeated_loss());
        assert_eq!(before.compare(run(0, 20000, 1000)), Status::Helped);
        assert_eq!(before.compare(run(16, 20000, 1000)), Status::NoBetter);
        assert_eq!(before.compare(run(0, 12000, 1000)), Status::Inconclusive);
        assert_eq!(before.compare(run(0, 20000, 700)), Status::Inconclusive);
    }
    #[test]
    fn a_faster_retry_can_prove_an_improvement_but_not_a_failure() {
        for (low, high) in [(2_000, 60_000), (24_000, 48_000)] {
            let lossy = run(12, low, 1000);
            assert_eq!(lossy.compare(run(0, high, 1000)), Status::Helped);
            assert_eq!(lossy.compare(run(12, high, 1000)), Status::Inconclusive);
            assert_eq!(
                run(12, high, 1000).compare(run(0, low, 1000)),
                Status::Inconclusive
            );
        }
    }

    #[test]
    fn one_burst_still_picture_or_local_drops_do_not_qualify() {
        let mut w = Window::default();
        let tick = Tick {
            ms: 1000,
            kbps: 20000,
            completed: 40,
            lost: 20,
            decoder_drops: 0,
        };
        for _ in 0..TICKS {
            w.push(tick);
        }
        assert!(!w.evidence().unwrap().repeated_loss());
        w.push(Tick {
            decoder_drops: 1,
            ..tick
        });
        assert!(w.evidence().is_none());
        for _ in 0..TICKS {
            w.push(Tick {
                completed: 1,
                ..tick
            });
        }
        assert!(w.evidence().is_none());
    }
}
