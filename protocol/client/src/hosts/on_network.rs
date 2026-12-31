//! Whether this device is on a network at all. Without one no search finds a PC, and a page that is
//! still empty can say so instead of only searching on.

use std::time::{Duration, Instant};

/// The page follows a cable or Wi-Fi within moments.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Reads the device's networks while no PC is known.
#[derive(Debug, Default)]
pub struct NetworkWatch {
    looked: Option<Instant>,
    offline: bool,
}

impl NetworkWatch {
    /// The device was on no network at the last look.
    pub fn offline(&self) -> bool {
        self.offline
    }

    /// Looks again when it is time, and only while the list of PCs is `empty`. True when the device
    /// has just come onto a network: a search is worth starting over then.
    pub fn look(&mut self, empty: bool, now: Instant) -> bool {
        self.look_with(empty, now, on_a_network)
    }

    fn look_with(&mut self, empty: bool, now: Instant, online: impl FnOnce() -> bool) -> bool {
        if !empty {
            *self = Self::default();
            return false;
        }
        let looked = self.looked;
        if looked.is_some_and(|at| now.saturating_duration_since(at) < LOOK_EVERY) {
            return false;
        }
        self.looked = Some(now);
        let was = std::mem::replace(&mut self.offline, !online());
        was && !self.offline
    }
}

/// Whether an interface is up with an address that somebody gave it. One that only made up its own
/// (link-local) is on no network yet: a cable or Wi-Fi without a router's answer. Unreadable
/// interfaces claim nothing.
fn on_a_network() -> bool {
    if_addrs::get_if_addrs().map_or(true, |list| {
        list.iter()
            .any(|i| i.is_oper_up() && !i.is_loopback() && !i.is_link_local())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_hears_of_a_lost_and_a_found_network() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = NetworkWatch::default();
        assert!(!watch.look_with(true, at(0), || false) && watch.offline());
        // Between two looks nothing is read.
        assert!(!watch.look_with(true, at(1), || unreachable!()) && watch.offline());
        assert!(watch.look_with(true, at(2), || true), "back on a network");
        assert!(!watch.offline());
        assert!(!watch.look_with(true, at(4), || true), "said once");
        // With a PC in the list nobody asks, and nothing old is kept.
        assert!(!watch.look_with(true, at(6), || false) && watch.offline());
        assert!(!watch.look_with(false, at(8), || unreachable!()) && !watch.offline());
    }
}
