//! What keeps frame generation from costing the stream anything: the work's GPU time against the
//! refresh, and which search is used when one fails.

use std::time::Duration;

use nightjar_core::frame_gen::{self, Method, Search, Trial};

use super::timing;

/// The work may be too much for this long before frame generation goes off.
const PATIENCE_US: u64 = 4_000_000;

/// Notices when search, check and draw are not done in time for the refresh they are for
/// ([`timing::work_us`]) for [`PATIENCE_US`] on end.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cost {
    average_us: Option<u64>,
    over_since_us: Option<u64>,
}

impl Cost {
    /// One picture's work took `took_us` on the GPU. True when it has been too much for too long.
    pub fn too_much(&mut self, now_us: u64, took_us: u64, refresh_us: u64) -> bool {
        let average = self
            .average_us
            .map_or(took_us, |average| (average * 7 + took_us) / 8);
        self.average_us = Some(average);
        if average <= timing::work_us(refresh_us) {
            self.over_since_us = None;
            return false;
        }
        now_us.saturating_sub(*self.over_since_us.get_or_insert(now_us)) >= PATIENCE_US
    }

    pub fn average_us(&self) -> Option<u64> {
        self.average_us
    }
}

/// So many of the last pictures' motions may come too late for the first refresh they are for, of 1000.
const LATE: u32 = 250;
/// For so long before something is done about it: with a smaller size to go to there is less to lose.
const LATE_PATIENCE_US: u64 = 2_000_000;

/// Notices when motions are too late for their refresh again and again for [`LATE_PATIENCE_US`] on end,
/// where the end of a search is known. What it took says less: another program's work may lie in between.
#[derive(Clone, Copy, Debug, Default)]
pub struct Late {
    /// Of 1000, over the last 32 pictures or so.
    share: u32,
    over_since_us: Option<u64>,
}

impl Late {
    /// One picture's motion was `late` or not. True when too many were for too long.
    pub fn too_many(&mut self, now_us: u64, late: bool) -> bool {
        self.share = (self.share * 31 + if late { 1000 } else { 0 }) / 32;
        if self.share <= LATE {
            self.over_since_us = None;
            return false;
        }
        now_us.saturating_sub(*self.over_since_us.get_or_insert(now_us)) >= LATE_PATIENCE_US
    }
}

/// The searches this device tried on the test pictures, less those that failed since.
#[derive(Clone, Debug, Default)]
pub struct Searches(Vec<Trial>);

impl Searches {
    pub fn tried(&mut self, trial: Trial) {
        (self.0).retain(|t| (t.search, t.size) != (trial.search, trial.size));
        eprintln!(
            "frame generation: {} at {}x{} found {:.0}% of the test motion in {:.2} ms",
            trial.search.name(),
            trial.size.0,
            trial.size.1,
            trial.right * 100.0,
            trial.took.as_secs_f64() * 1000.0
        );
        self.0.push(trial);
    }

    /// The search to use on a screen with this refresh.
    pub fn choose(&self, refresh_us: u64, method: Method) -> Option<Trial> {
        frame_gen::choose(&self.0, Duration::from_micros(refresh_us), method)
    }

    /// Whether any found the test motion, however long it took.
    pub fn any_right(&self) -> bool {
        self.0.iter().any(|t| t.right >= frame_gen::MIN_RIGHT)
    }

    /// `search` is not asked again.
    pub fn failed(&mut self, search: Search) {
        self.0.retain(|trial| trial.search != search);
    }
}
