//! When a picture came on the screen on Windows, for the `evenness:` line (`evenness`). Windows has no
//! answer for that like Wayland's: DXGI's counters tell the refresh of a V-Sync present, but with
//! tearing they stood still on one screen of a 7900 XT and followed on another, where the refresh they
//! named did not count the scans of a VRR display (it stayed for one present in seven that had a scan
//! of its own). So a time comes from one of two places the stream reads anyway:
//!
//! - **The scan line** before each present of a VRR stream (`race_probe`), once the display was seen
//!   to follow its presents. The reading before the next present says when the last scan began, and
//!   with the scan's length whether that is the first scan after this picture's present. No scan
//!   since then means that the picture had none of its own. A picture the stream repeats itself
//!   (`lfc`) is told by the reading before its first repeat.
//! - **DXGI's statistics**, where a V-Sync stream reads them for its misses (`present::MissWatch`).
//!
//! Anything else is said to be unknown, and the line then gives the present calls, by that name. What
//! a time from here does not say is that the scan held this very picture.
//!
//! Nothing here calls Windows: a picture costs some additions and one or two histogram buckets.

use super::evenness::{Evenness, Way};
use super::scanline::Beam;
use crate::timing_csv::Flip;

/// A reading this much before the picture could have been scanned still counts as its scan: the
/// reading and the present lie some microseconds apart, and the scan line's clock is not ours.
const EARLY_US: u64 = 250;
/// Scans that follow each other without a gap begin this close to a multiple of the scan's length.
const CHAINED_US: u64 = 500;
/// V-Sync presents whose statistics may still come.
const KEPT: usize = 8;

/// The scan line right before a present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    /// How long ago the last scan began.
    since_scan_us: u64,
    /// How long it still draws the picture's rows, 0 once it is through them.
    left_us: u64,
    /// How long a scan takes.
    scan_us: u64,
}

impl Reading {
    pub fn new(beam: &Beam, line: u32) -> Self {
        let sample = super::scanline::Sample {
            at_ns: 0,
            line,
            vblank: false,
        };
        Self {
            since_scan_us: beam.since_scan_ns(&sample) / 1000,
            left_us: beam.scan_left_ns(&sample).unwrap_or(0) / 1000,
            scan_us: beam.scan_ns / 1000,
        }
    }
}

/// What Windows told at a picture's present.
#[derive(Clone, Copy, Debug)]
pub enum Told {
    /// The scan line of a display that follows the presents.
    Scan(Reading),
    /// DXGI's statistics after a V-Sync present.
    Refresh(Flip),
    Nothing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Source {
    #[default]
    None,
    Scan,
    Refresh,
}

/// What the scan line before the next present says of a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scanned {
    /// Its scan began at this time (µs).
    At(u64),
    /// None began before the next present came.
    Never,
    /// One did, and the display may have waited in between: not known when.
    Unknown,
}

/// The first scan after `free_us`, when the display could take the picture, given that the last one
/// began at `began_us` and a scan takes `scan_us`.
fn scanned(free_us: u64, began_us: u64, scan_us: u64) -> Scanned {
    if began_us + EARLY_US < free_us {
        return Scanned::Never;
    }
    let after_us = began_us.saturating_sub(free_us);
    if scan_us == 0 || after_us + CHAINED_US < scan_us {
        return Scanned::At(began_us);
    }
    // The display drew more than once since: known when only if it never stopped in between.
    let scans = (after_us + CHAINED_US) / scan_us;
    if (scans * scan_us).abs_diff(after_us) <= CHAINED_US {
        Scanned::At(began_us.saturating_sub(scans * scan_us))
    } else {
        Scanned::Unknown
    }
}

#[derive(Default)]
pub struct ScreenTimes {
    /// The PC's intervals, and the screen's where they are known.
    even: Evenness,
    /// The present calls, for every picture.
    calls: Way,
    source: Source,
    /// The picture the next reading tells about: its RTP timestamp, and when the display was free
    /// for it.
    waiting: Option<(u32, u64)>,
    /// The last V-Sync presents: their count in the swap chain and the picture's RTP timestamp.
    issued: [Option<(u32, u32)>; KEPT],
    next: usize,
    /// The present DXGI's statistics told of last.
    told: u32,
    by_scan: u64,
    by_refresh: u64,
    never: u64,
}

impl ScreenTimes {
    /// Picture `number`, which the PC stamped `rtp`, was presented: the call went out at `issued_us`
    /// and came back at `returned_us`. `refresh_us` is the display's shortest refresh.
    pub fn presented(
        &mut self,
        (number, rtp): (u32, u32),
        issued_us: u64,
        returned_us: u64,
        refresh_us: u64,
        told: Told,
    ) {
        self.even.presented(number, rtp);
        self.calls.at(rtp, returned_us, refresh_us);
        let source = match told {
            Told::Scan(_) => Source::Scan,
            Told::Refresh(_) => Source::Refresh,
            Told::Nothing => Source::None,
        };
        if source != self.source {
            // The two are not told from one clock, and what was asked of one the other cannot answer.
            self.source = source;
            self.waiting = None;
            self.issued = Default::default();
            self.even.screen.restart();
        }
        match told {
            Told::Scan(reading) => self.scan(rtp, issued_us, reading),
            Told::Refresh(flip) => self.refresh(rtp, refresh_us, flip),
            Told::Nothing => {}
        }
    }

    fn scan(&mut self, rtp: u32, issued_us: u64, reading: Reading) {
        if self.told_by(issued_us, reading) == Some(Scanned::Never) {
            self.never += 1;
        }
        self.waiting = Some((rtp, issued_us + reading.left_us));
    }

    /// The scan line at `now_us`, before the stream shows the picture on the display again: the
    /// repeat's own scan would leave that picture without a time ([`ScreenTimes::redrawn`]). One
    /// whose scan has not begun yet stays without: it may still be on its way.
    pub fn before_repeat(&mut self, now_us: u64, reading: Reading) {
        self.told_by(now_us, reading);
    }

    /// What a reading at `now_us` says of the picture that waits for one.
    fn told_by(&mut self, now_us: u64, reading: Reading) -> Option<Scanned> {
        let (before, free_us) = self.waiting.take()?;
        let began_us = now_us.saturating_sub(reading.since_scan_us);
        let said = scanned(free_us, began_us, reading.scan_us);
        if let Scanned::At(at_us) = said {
            self.by_scan += 1;
            self.even.screen.at(before, at_us, reading.scan_us);
        }
        Some(said)
    }

    fn refresh(&mut self, rtp: u32, refresh_us: u64, flip: Flip) {
        self.issued[self.next % KEPT] = Some((flip.present_count, rtp));
        self.next += 1;
        let (count, refresh) = (flip.stat_present_count, flip.stat_present_refresh);
        if count == self.told || count == 0 || refresh == 0 || flip.stat_sync_us == 0 {
            return;
        }
        self.told = count;
        let Some((_, rtp)) = self.issued.iter().flatten().find(|(of, _)| *of == count) else {
            return;
        };
        let behind = u64::from(flip.stat_sync_refresh.wrapping_sub(refresh));
        let Some(at_us) = flip.stat_sync_us.checked_sub(behind * refresh_us) else {
            return;
        };
        self.by_refresh += 1;
        self.even.screen.at(*rtp, at_us, refresh_us);
    }

    /// A present without a new picture (the overlay, a pointer) or one that failed: a scan after it
    /// may be its own, so the picture before it stays without a time.
    pub fn redrawn(&mut self) {
        self.waiting = None;
    }

    /// The window moved to another display: everything starts over (`Evenness::new_display`).
    pub fn new_display(&mut self) {
        let mut even = std::mem::take(&mut self.even);
        even.new_display();
        *self = Self {
            even,
            ..Self::default()
        };
    }

    /// The figures in one line, None before there were two pictures.
    pub fn line(&self) -> Option<String> {
        let (known, all) = (self.even.screen.intervals(), self.calls.intervals());
        if all == 0 {
            return None;
        }
        let (since, own) = (self.even.since(), self.even.pcs_own(None));
        // A picture without a refresh of its own was told of too: many of them are the worst there is
        // to say, and must not read as "not told".
        let told = known + self.never as usize;
        if told * 2 < all {
            return Some(format!(
                "{since}Windows did not tell when the screen showed the pictures ({told} of {all} intervals), so this is no time on \
                 the screen: from picture to picture the present calls were off the PC's timing by {}; {own}",
                self.calls.figures()
            ));
        }
        if known == 0 {
            return Some(format!(
                "{since}{} of {all} pictures had no refresh of their own before the next one came, so there is no rhythm on the \
                 screen to give; {own}",
                self.never
            ));
        }
        let mut from = Vec::new();
        if self.by_scan > 0 {
            from.push(format!(
                "the scan line ({} pictures, {} more had no refresh of their own before the next one came)",
                self.by_scan, self.never
            ));
        }
        if self.by_refresh > 0 {
            from.push(format!("DXGI's statistics ({} pictures)", self.by_refresh));
        }
        Some(format!(
            "{since}from picture to picture the screen was off the PC's timing by {}, going by {}; {own}",
            self.even.screen.figures(),
            from.join(" and ")
        ))
    }
}

#[cfg(test)]
mod tests;
