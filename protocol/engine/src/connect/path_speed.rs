//! What the path to the PC carries, for a PyroWave stream whose bitrate is automatic.
//!
//! A network port knows its own speed, not that of what lies behind it: a 2.5 Gbit/s port with a
//! Wi-Fi mesh after it. The automatic bitrate took nine tenths of the port's speed, which the mesh
//! then lost. So a port faster than gigabit is believed only once a download before the stream, a
//! fraction of a second long, came about as fast. The PC allows few of those and none while it
//! streams, so an answer is kept for a while, the player's own connection test over the same port
//! tells one too, and an older one counts where there is no new one.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use nightjar_policy::pyrowave::UNKNOWN_LINK_DEFAULT_CAP_KBPS;

use crate::http::{Error, Untested};

/// How long an answer counts before the path is tested again: a radio's speed changes.
const KEPT: Duration = Duration::from_secs(10 * 60);
/// How long ago a stream may have counted on an answer for the next one, whose own test failed, to
/// count on it as well: this computer may have moved to another network since. A reconnect goes on
/// where its stream was, however long ago that began.
const OLD: Duration = Duration::from_secs(60 * 60);
/// Ports up to this speed (Mbit/s) are taken at their word: what lies behind them is as fast.
const GIGABIT: u32 = 1_000;
/// A download never gets a port's whole speed, on a clean cable about 94 percent. From this share
/// on it is the port's (percent); the stream takes no more than as much of it. The download itself
/// is not what holds back a port up to 5 Gbit/s: a laptop that also sent it to itself read 8,600 to
/// 11,100 Mbit/s (26 December 2026).
const WHOLE: f64 = 90.0;

/// The stream that is about to start.
#[derive(Clone, Copy, Debug)]
pub struct Start {
    /// The speed of the port toward the PC (Mbit/s), 0 when it is not known.
    pub port_mbps: u32,
    /// The bitrate for that speed, and the one its mode gets on the slowest link (kbit/s).
    pub automatic_kbps: u32,
    pub least_kbps: u32,
    /// The pace calibrated for this network (Mbit/s), 0 without one.
    pub pace_mbps: u32,
    /// A reconnect, the player's own or not, never tests: they wait for the picture, and the PC may
    /// still hold the last stream.
    pub reconnects: bool,
    /// Not where the player limits mobile data, which the test would use.
    pub may_test: bool,
}

#[derive(Clone, Debug)]
struct Path {
    address: String,
    /// The port it was tested on.
    port_mbps: u32,
    /// The last answer (Mbit/s) and when it came or a stream last counted on it.
    found: Option<(f64, Instant)>,
    /// When the last test ran, also one that hung.
    tested: Instant,
}

/// The last test of each path.
#[derive(Debug, Default)]
pub struct PathSpeed(Mutex<Vec<Path>>);

/// This program's.
pub static PATH_SPEED: PathSpeed = PathSpeed(Mutex::new(Vec::new()));

impl PathSpeed {
    /// The speed (Mbit/s) the automatic bitrate counts on toward `address`: the port's, or less
    /// where the path or the pace is slower.
    pub fn toward(
        &self,
        address: &str,
        start: Start,
        now: Instant,
        test: impl FnOnce() -> Result<f64, Untested>,
    ) -> u32 {
        let port_mbps = start.port_mbps;
        if port_mbps <= GIGABIT
            || start.automatic_kbps <= start.least_kbps.max(UNKNOWN_LINK_DEFAULT_CAP_KBPS)
        {
            return port_mbps;
        }
        // Not held during the test: a start to another PC does not wait for it.
        let known = (self.paths().iter())
            .find(|path| path.address == address && path.port_mbps == port_mbps)
            .cloned();
        let since = |at| now.saturating_duration_since(at);
        let may_test = start.may_test && !start.reconnects;
        let mut own = None;
        if may_test && known.is_none_or(|path| since(path.tested) >= KEPT) {
            match test() {
                Ok(mbps) => {
                    eprintln!(
                        "nightjar: PyroWave: the path to the PC carries {mbps:.0} Mbit/s, the port {port_mbps}"
                    );
                    own = Some((mbps, now));
                    self.keep(address, port_mbps, own, now);
                }
                Err(Untested { err, began }) => {
                    eprintln!("nightjar: PyroWave: the path was not tested: {err}");
                    // One that hung is not waited for again at the next start. A PC that refuses it
                    // does so at once, one that does not answer now may do then, and so may a player
                    // want it who gave up.
                    if began && !matches!(err, Error::Cancelled) {
                        self.keep(address, port_mbps, self.found(address, port_mbps), now);
                    }
                }
            }
        }
        // Read again: another start may have found one during the test.
        let counts = |&(_, at): &(f64, Instant)| start.reconnects || since(at) < OLD;
        let path = own
            .or_else(|| self.found(address, port_mbps).filter(counts))
            .map(|(mbps, _)| (mbps, now));
        let mut paths = self.paths();
        let kept = paths.iter_mut().find(|path| path.address == address);
        if let Some(kept) = kept.filter(|path| path.port_mbps == port_mbps) {
            kept.found = path;
        }
        least(port_mbps, path.map(|(mbps, _)| mbps), start.pace_mbps)
    }

    /// The player's own connection test found this through a port of this speed; 0, over Wi-Fi or
    /// where the port is not known, tells nothing about any.
    pub fn learned(&self, address: &str, port_mbps: u32, mbps: f64, now: Instant) {
        if port_mbps > 0 {
            self.keep(address, port_mbps, Some((mbps, now)), now);
        }
    }

    /// The last answer through this port, however old.
    fn found(&self, address: &str, port_mbps: u32) -> Option<(f64, Instant)> {
        let paths = self.paths();
        let mut known = paths.iter().filter(|path| path.address == address);
        known.find(|path| path.port_mbps == port_mbps)?.found
    }

    fn keep(&self, address: &str, port_mbps: u32, found: Option<(f64, Instant)>, tested: Instant) {
        let mut paths = self.paths();
        paths.retain(|path| path.address != address);
        paths.push(Path {
            address: address.to_owned(),
            port_mbps,
            found,
            tested,
        });
    }

    fn paths(&self) -> MutexGuard<'_, Vec<Path>> {
        self.0.lock().unwrap_or_else(|held| held.into_inner())
    }
}

/// The slowest of the port, the path and the pace, as far as they are known.
fn least(port_mbps: u32, path: Option<f64>, pace_mbps: u32) -> u32 {
    let path = path
        .filter(|found| found * 100.0 < f64::from(port_mbps) * WHOLE)
        // 0 would be a link nobody knows, which gets more.
        .map(|found| found.max(1.0) as u32);
    let pace = Some(pace_mbps).filter(|&pace| pace > 0);
    [path, pace].into_iter().flatten().fold(port_mbps, u32::min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::pyrowave::{default_kbps, minimum_kbps};

    const MINUTE: Duration = Duration::from_secs(60);

    fn never() -> Result<f64, Untested> {
        panic!("no test wanted")
    }

    fn untested(err: Error, began: bool) -> Result<f64, Untested> {
        Err(Untested { err, began })
    }

    /// The PC said no, or nothing at all.
    fn refused() -> Result<f64, Untested> {
        untested(Error::Malformed("busy".into()), false)
    }

    fn hangs() -> Result<f64, Untested> {
        untested(Error::Malformed("nothing more came".into()), true)
    }

    /// A stream in this mode on a port of this speed.
    fn start(width: u32, height: u32, fps: u32, port_mbps: u32) -> Start {
        Start {
            port_mbps,
            automatic_kbps: default_kbps(width, height, fps, port_mbps),
            least_kbps: minimum_kbps(width, height, fps),
            pace_mbps: 0,
            reconnects: false,
            may_test: true,
        }
    }

    /// 4K at 120 fps on a 2.5 Gbit/s port.
    fn uhd() -> Start {
        start(3840, 2160, 120, 2_500)
    }

    /// The same as a reconnect.
    fn again() -> Start {
        Start {
            reconnects: true,
            ..uhd()
        }
    }

    #[test]
    fn a_fast_port_counts_on_what_the_path_behind_it_carries() {
        let now = Instant::now();
        let toward = |answer| PathSpeed::default().toward("pc", uhd(), now, || answer);
        assert_eq!(uhd().automatic_kbps, 2_250_000);
        assert_eq!(toward(Ok(1_800.0)), 1_800);
        assert_eq!(default_kbps(3840, 2160, 120, 1_800), 1_620_000);
        // A cable's whole speed less what a download loses of it, or no answer: the port's own.
        for answer in [Ok(2_350.0), Ok(2_250.0), Ok(3_100.0), refused(), hangs()] {
            assert_eq!(toward(answer), 2_500);
        }
        // Never more than came through.
        assert_eq!(toward(Ok(2_249.0)), 2_249);
        // Next to nothing is not unknown.
        assert_eq!(toward(Ok(0.4)), 1);
    }

    #[test]
    fn an_answer_is_kept_for_ten_minutes_and_for_its_path() {
        let speed = PathSpeed::default();
        let begun = Instant::now();
        let soon = begun + KEPT - Duration::from_secs(1);
        assert_eq!(speed.toward("pc", uhd(), begun, || Ok(1_800.0)), 1_800);
        assert_eq!(speed.toward("pc", uhd(), soon, never), 1_800);
        let later = begun + KEPT;
        assert_eq!(speed.toward("pc", uhd(), later, || Ok(1_700.0)), 1_700);
        assert_eq!(speed.toward("other", uhd(), later, || Ok(1_900.0)), 1_900);
        assert_eq!(speed.toward("pc", uhd(), later, never), 1_700);
        let faster = start(3840, 2160, 120, 5_000);
        let found = speed.toward("other", faster, later, || Ok(4_000.0));
        assert_eq!(found, 4_000);
    }

    #[test]
    fn an_old_answer_beats_none() {
        let speed = PathSpeed::default();
        let begun = Instant::now();
        // A reconnect tests nothing, also without an answer.
        assert_eq!(speed.toward("pc", again(), begun, never), 2_500);
        assert_eq!(speed.toward("pc", uhd(), begun, || Ok(1_800.0)), 1_800);
        // It goes on where its stream was, however long that ran.
        let hours = begun + 300 * MINUTE;
        assert_eq!(speed.toward("pc", again(), hours, never), 1_800);
        // The PC refused the test: the next start asks again.
        let later = begun + 20 * MINUTE;
        assert_eq!(speed.toward("pc", uhd(), later, refused), 1_800);
        assert_eq!(speed.toward("pc", uhd(), later, || Ok(1_900.0)), 1_900);
        // After an hour it may be that of another network.
        let hour = later + OLD;
        assert_eq!(speed.toward("pc", uhd(), hour, refused), 2_500);
        assert_eq!(speed.toward("pc", uhd(), hour, hangs), 2_500);
        assert_eq!(speed.toward("pc", uhd(), hour, never), 2_500);
    }

    #[test]
    fn an_answer_is_as_old_as_the_last_stream_that_counted_on_it() {
        let speed = PathSpeed::default();
        let begun = Instant::now();
        assert_eq!(speed.toward("pc", uhd(), begun, || Ok(1_800.0)), 1_800);
        // A stream of five hours that dropped and came back. The PC still counts it when the player
        // starts the next one.
        let hours = begun + 300 * MINUTE;
        assert_eq!(speed.toward("pc", again(), hours, never), 1_800);
        let soon = hours + 20 * MINUTE;
        assert_eq!(speed.toward("pc", uhd(), soon, refused), 1_800);
        // One that did not count on it any more reconnects without it, too.
        let late = soon + OLD;
        assert_eq!(speed.toward("pc", uhd(), late, refused), 2_500);
        assert_eq!(speed.toward("pc", again(), late + MINUTE, never), 2_500);
    }

    #[test]
    fn a_start_whose_test_failed_counts_on_what_another_found_meanwhile() {
        for began in [false, true] {
            let speed = PathSpeed::default();
            let now = Instant::now();
            let other = || {
                assert_eq!(speed.toward("pc", uhd(), now, || Ok(1_800.0)), 1_800);
                untested(Error::Malformed("busy".into()), began)
            };
            assert_eq!(speed.toward("pc", uhd(), now, other), 1_800);
            assert_eq!(speed.toward("pc", uhd(), now + MINUTE, never), 1_800);
        }
    }

    #[test]
    fn a_data_limit_tests_nothing_and_wakes_no_old_answer() {
        let speed = PathSpeed::default();
        let begun = Instant::now();
        let limited = Start {
            may_test: false,
            ..uhd()
        };
        assert_eq!(speed.toward("pc", limited, begun, never), 2_500);
        assert_eq!(speed.toward("pc", uhd(), begun, || Ok(1_800.0)), 1_800);
        assert_eq!(speed.toward("pc", limited, begun + MINUTE, never), 1_800);
        assert_eq!(
            speed.toward("pc", limited, begun + MINUTE + OLD, never),
            2_500
        );
    }

    #[test]
    fn a_test_that_hangs_is_not_repeated_at_the_next_start() {
        let speed = PathSpeed::default();
        let begun = Instant::now();
        assert_eq!(speed.toward("pc", uhd(), begun, hangs), 2_500);
        assert_eq!(speed.toward("pc", uhd(), begun, never), 2_500);
        let later = begun + KEPT;
        assert_eq!(speed.toward("pc", uhd(), later, || Ok(1_800.0)), 1_800);
        let later = later + KEPT;
        assert_eq!(speed.toward("pc", uhd(), later, hangs), 1_800);
        assert_eq!(speed.toward("pc", uhd(), later, never), 1_800);
        // The player who gave up on it may well want it the next time.
        let later = later + KEPT;
        let cancelled = || untested(Error::Cancelled, true);
        assert_eq!(speed.toward("pc", uhd(), later, cancelled), 1_800);
        assert_eq!(speed.toward("pc", uhd(), later, || Ok(1_600.0)), 1_600);
    }

    #[test]
    fn a_pc_that_does_not_answer_yet_is_asked_again() {
        let speed = PathSpeed::default();
        let now = Instant::now();
        assert_eq!(speed.toward("pc", uhd(), now, refused), 2_500);
        assert_eq!(speed.toward("pc", uhd(), now, || Ok(1_800.0)), 1_800);
    }

    #[test]
    fn the_players_own_connection_test_counts_on_its_port() {
        let speed = PathSpeed::default();
        let now = Instant::now();
        speed.learned("pc", 2_500, 1_700.0, now);
        assert_eq!(speed.toward("pc", uhd(), now, never), 1_700);
        assert_eq!(speed.toward("other", uhd(), now, refused), 2_500);
        // One over Wi-Fi says nothing about the cable that comes after it, or came before.
        speed.learned("pc", 0, 480.0, now);
        assert_eq!(speed.toward("pc", uhd(), now, never), 1_700);
        speed.learned("other", 0, 480.0, now);
        assert_eq!(speed.toward("other", uhd(), now, || Ok(2_350.0)), 2_500);
        // Nor does one through a slower port.
        speed.learned("third", 1_000, 940.0, now);
        assert_eq!(speed.toward("third", uhd(), now, || Ok(2_350.0)), 2_500);
    }

    #[test]
    fn a_start_to_another_pc_does_not_wait_for_the_test() {
        let speed = PathSpeed::default();
        let now = Instant::now();
        let found = speed.toward("pc", uhd(), now, || {
            // From within the test, which would never end if it held the answers.
            assert_eq!(speed.toward("other", uhd(), now, || Ok(1_900.0)), 1_900);
            Ok(1_800.0)
        });
        assert_eq!(found, 1_800);
        assert_eq!(speed.toward("other", uhd(), now, never), 1_900);
    }

    #[test]
    fn a_calibrated_pace_is_not_exceeded_and_replaces_no_test() {
        let speed = PathSpeed::default();
        let now = Instant::now();
        let paced = |pace_mbps| Start { pace_mbps, ..uhd() };
        let found = speed.toward("pc", paced(2_500), now, || Ok(1_800.0));
        assert_eq!(found, 1_800);
        assert_eq!(speed.toward("pc", paced(1_500), now, never), 1_500);
    }

    #[test]
    fn nobody_waits_where_the_answer_changes_nothing() {
        let speed = PathSpeed::default();
        let now = Instant::now();
        // Gigabit and slower ports and unknown links, also in modes that need more than they carry.
        for port in [0, 100, 1_000] {
            for (width, height, fps) in [(1920, 1080, 120), (3840, 2160, 120), (5120, 1440, 240)] {
                let start = start(width, height, fps, port);
                assert_eq!(speed.toward("pc", start, now, never), port);
            }
        }
        // Modes that a gigabit carries, and one that gets its least already.
        let full_hd = start(1920, 1080, 120, 2_500);
        assert_eq!(speed.toward("pc", full_hd, now, never), 2_500);
        let least = start(3840, 2160, 240, 2_500);
        assert_eq!(speed.toward("pc", least, now, never), 2_500);
        // Slightly above what is assumed for an unknown link, the test runs.
        let above = Start {
            automatic_kbps: UNKNOWN_LINK_DEFAULT_CAP_KBPS + 1,
            least_kbps: 0,
            ..uhd()
        };
        assert_eq!(speed.toward("pc", above, now, || Ok(1_200.0)), 1_200);
    }
}
