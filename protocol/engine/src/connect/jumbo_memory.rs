//! Remembers which PC and wired network passed the jumbo packet test, so a launch there does not
//! spend two seconds on it again.
//!
//! A pass belongs to one path: the PC's address, this device's address toward it, the link's speed
//! and the largest packet the network adapter sends. It is used up by the stream it lets start
//! untested and written back only when that stream ends with good video. Whatever goes wrong in
//! between, a black picture, a crash or an app that is closed, brings the test back. So does
//! another path, a larger packet or a week without a test. A failed test is never remembered.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rubylight_protocol::video_packet::STOCK_MAX_VIDEO_PACKET;
use serde::{Deserialize, Serialize};

use super::preflight::{JumboProbeOutcome, run_jumbo_probe};
use crate::hosts::io::{GuardedJsonFile, dir_lock};
use crate::http;
use crate::video::VideoStats;

const FILE: &str = "jumbo_paths.json";
/// Seconds a pass counts for: a switch or cable changed without a new address or link speed.
const MAX_AGE: u64 = 7 * 24 * 60 * 60;
/// Lost frames that may be a single hiccup.
const FEW_FRAMES: u64 = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Pass {
    packet_size: u16,
    path: String,
    /// Unix seconds of the test.
    tested: u64,
}

type Passes = BTreeMap<String, Pass>;

/// The path to one PC as it is now, and the file its last pass is kept in.
#[derive(Clone, Debug)]
pub struct JumboPath {
    file: GuardedJsonFile,
    host: String,
    path: String,
    /// The test this start relies on, written down when its stream ends well.
    pass: Option<Pass>,
    /// Whether that test was an earlier start's.
    untested: bool,
}

impl JumboPath {
    /// The path to the PC `host` (its unique ID) at `address`, over a wired link of `link_mbps`.
    /// None when it cannot be told from another one, and is tested every time: Wi-Fi or an unknown
    /// link, a name instead of an address, no route, or a system that does not tell its packet
    /// limit (Apple's).
    pub fn new(dir: &Path, host: &str, address: &str, link_mbps: u32) -> Option<Self> {
        let remote: IpAddr = address.trim_matches(['[', ']']).parse().ok()?;
        let (local, mtu) = crate::session::route_toward(SocketAddr::new(remote, 9)).ok()?;
        Self::between(dir, host, (local, remote), link_mbps, mtu?)
    }

    fn between(
        dir: &Path,
        host: &str,
        (local, remote): (IpAddr, IpAddr),
        link_mbps: u32,
        mtu: u32,
    ) -> Option<Self> {
        (!host.is_empty() && !local.is_unspecified() && link_mbps > 0).then(|| Self {
            file: GuardedJsonFile::new(dir.join(FILE), dir_lock(dir), true),
            host: host.to_owned(),
            path: format!("{local} > {remote} ({link_mbps} Mbit/s, MTU {mtu})"),
            pass: None,
            untested: false,
        })
    }

    /// Whether this start sends jumbo packets without a test of its own.
    pub fn untested(&self) -> bool {
        self.untested
    }

    /// Takes the pass for packets of `packet_size` on this path, if there is a recent one. It is
    /// gone from the file then, or not used.
    fn take(&mut self, packet_size: u16, now: u64) -> bool {
        let mut found = None;
        let taken = self.change(|passes| {
            found = passes.remove(&self.host);
            found.is_some()
        });
        self.pass = found.filter(|pass| {
            taken
                && pass.path == self.path
                && pass.packet_size >= packet_size
                // A clock set back leaves a test in the future: test again.
                && now.checked_sub(pass.tested).is_some_and(|age| age < MAX_AGE)
        });
        self.untested = self.pass.is_some();
        self.untested
    }

    /// This start tested packets of `packet_size`, and they passed.
    fn tested(&mut self, packet_size: u16, now: u64) {
        self.pass = Some(Pass {
            packet_size,
            path: self.path.clone(),
            tested: now,
        });
    }

    /// A stream of `packet_size` packets on this path ended. Good video keeps the pass for the next
    /// start; lost video means a test.
    pub fn stream_ended(&self, packet_size: i32, video: &VideoStats) {
        if packet_size <= i32::from(STOCK_MAX_VIDEO_PACKET) {
            return;
        }
        if lost_video(video) {
            eprintln!(
                "nightjar: jumbo video packets: {} of {} frames lost, testing the network again next time",
                video.frame_drops,
                video.frames_completed + video.frame_drops
            );
            self.change(|passes| passes.remove(&self.host).is_some());
        } else if let Some(pass) = &self.pass {
            self.change(|passes| {
                passes.insert(self.host.clone(), pass.clone());
                true
            });
        }
    }

    /// Whether the file now holds what `change` made of it. Losing it only costs another test, so
    /// a failed write is a log line.
    fn change(&self, change: impl FnOnce(&mut Passes) -> bool) -> bool {
        let _guard = self.file.lock();
        let mut passes: Passes = self.file.read_json_or_default();
        if !change(&mut passes) {
            return true;
        }
        let written = serde_json::to_vec_pretty(&passes)
            .map_err(std::io::Error::other)
            .and_then(|text| self.file.write_bytes(&text));
        if let Err(e) = &written {
            eprintln!("nightjar: the jumbo packet test could not be remembered: {e}");
        }
        written.is_ok()
    }
}

/// No picture at all, or at least 1% of the frames and more than a hiccup.
fn lost_video(video: &VideoStats) -> bool {
    let frames = video.frames_completed + video.frame_drops;
    video.frames_completed == 0
        || (video.frame_drops >= FEW_FRAMES && video.frame_drops * 100 >= frames)
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// [`run_jumbo_probe`], unless `path` passed it lately. Without a path it always runs.
pub fn jumbo_packets(
    path: Option<&mut JumboPath>,
    candidate: u16,
    route_packet_size: i32,
    requested_packet_size: u32,
    jumbo_frames: bool,
    probe_fn: impl FnMut(u32, u32, u32, u32) -> Result<http::pace::Measurement, http::Error>,
) -> JumboProbeOutcome {
    let probe = || {
        run_jumbo_probe(
            candidate,
            route_packet_size,
            requested_packet_size,
            jumbo_frames,
            probe_fn,
        )
    };
    let Some(path) = path else {
        return probe();
    };
    if path.take(candidate, unix_seconds()) {
        eprintln!(
            "nightjar: jumbo video packets: asking for {candidate} bytes, which passed on this network before"
        );
        return JumboProbeOutcome {
            packet_size: i32::from(candidate),
            passed: true,
            fallback_notice: false,
        };
    }
    let outcome = probe();
    if outcome.passed {
        path.tested(candidate, unix_seconds());
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;
    const HERE: Route = ("pc", "192.0.2.10", "192.0.2.20", 2500, 9000);

    /// PC, address here, address there, Mbit/s, MTU.
    type Route = (&'static str, &'static str, &'static str, u32, u32);

    /// A folder of its own, removed again at the end.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nj-jumbo-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// The path as a new start finds it.
        fn path(&self, (host, local, remote, link, mtu): Route) -> JumboPath {
            let ends = (local.parse().unwrap(), remote.parse().unwrap());
            JumboPath::between(&self.0, host, ends, link, mtu).unwrap()
        }

        /// A stream on `route` whose test passed at `tested`, and which ended well.
        fn passed(&self, route: Route, packet_size: u16, tested: u64) {
            let mut path = self.path(route);
            path.tested(packet_size, tested);
            path.stream_ended(i32::from(packet_size), &video(6000, 3));
        }

        /// One start on `HERE`: the path it leaves, and whether it tested the network.
        fn start(&self) -> (JumboPath, bool) {
            let mut path = self.path(HERE);
            let mut tests = 0;
            let outcome = jumbo_packets(Some(&mut path), 8192, 1392, 0, true, |_, _, _, _| {
                tests += 1;
                Ok(http::pace::Measurement {
                    expected: 1000,
                    sent: 1000,
                    received: 1000,
                    sender_ms: 2000.0,
                    frames: 120,
                    ..Default::default()
                })
            });
            assert!(outcome.passed && !outcome.fallback_notice);
            assert_eq!(outcome.packet_size, 8192);
            assert_eq!(path.untested(), tests == 0);
            (path, tests > 0)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn video(frames_completed: u64, frame_drops: u64) -> VideoStats {
        VideoStats {
            frames_completed,
            frame_drops,
            ..Default::default()
        }
    }

    #[test]
    fn a_pass_counts_for_its_pc_its_network_and_its_packet_size() {
        let folder = Folder::new("key");
        assert!(!folder.path(HERE).take(8192, NOW));
        for (size, taken, why) in [
            (8192, true, "the packets that passed"),
            (4000, true, "smaller packets fit too"),
            (8900, false, "larger ones were never tested"),
        ] {
            folder.passed(HERE, 8192, NOW);
            assert_eq!(folder.path(HERE).take(size, NOW), taken, "{why}");
        }
        for (other, why) in [
            (("pc-2", HERE.1, HERE.2, HERE.3, HERE.4), "another PC"),
            (
                (HERE.0, "198.51.100.10", HERE.2, HERE.3, HERE.4),
                "another address here",
            ),
            (
                (HERE.0, HERE.1, "192.0.2.21", HERE.3, HERE.4),
                "another address there",
            ),
            ((HERE.0, HERE.1, HERE.2, 1000, HERE.4), "another link speed"),
            (
                (HERE.0, HERE.1, HERE.2, HERE.3, 1500),
                "an adapter back at normal packets",
            ),
        ] {
            folder.passed(HERE, 8192, NOW);
            assert!(!folder.path(other).take(8192, NOW), "{why}");
        }
    }

    #[test]
    fn a_pass_expires_and_a_clock_set_back_does_not_extend_it() {
        let folder = Folder::new("age");
        for (now, taken) in [
            (NOW + MAX_AGE - 1, true),
            (NOW + MAX_AGE, false),
            (NOW - 1, false),
        ] {
            folder.passed(HERE, 8192, NOW);
            assert_eq!(folder.path(HERE).take(8192, now), taken);
        }
    }

    #[test]
    fn a_good_stream_saves_the_next_start_its_test() {
        let folder = Folder::new("good");
        let (first, tested) = folder.start();
        assert!(tested);
        first.stream_ended(8160, &video(6000, 3));
        for _ in 0..2 {
            let (next, tested) = folder.start();
            assert!(!tested);
            next.stream_ended(8160, &video(6000, 3));
        }
    }

    #[test]
    fn a_start_that_never_said_how_it_ended_brings_the_test_back() {
        let folder = Folder::new("killed");
        folder.start().0.stream_ended(8160, &video(6000, 0));
        // The picture stays black, and the player closes the app: nothing calls `stream_ended`.
        assert!(!folder.start().1);
        assert!(folder.start().1);
    }

    #[test]
    fn lost_video_and_normal_packets_leave_no_pass() {
        let folder = Folder::new("lost");
        for (packet_size, ended) in [
            (8160, video(6000, 200)),
            (8160, video(0, 0)),
            (1392, video(6000, 0)),
        ] {
            folder.start().0.stream_ended(packet_size, &ended);
            assert!(folder.start().1, "{packet_size} {ended:?}");
        }
        // A stream that reconnected without asking again still says that the path is bad.
        folder.passed(HERE, 8192, unix_seconds());
        folder.path(HERE).stream_ended(8160, &video(6000, 200));
        assert!(folder.start().1);
    }

    #[test]
    fn a_failed_test_is_not_remembered() {
        let folder = Folder::new("failed");
        folder.passed(HERE, 4000, unix_seconds());
        let mut path = folder.path(HERE);
        let outcome = jumbo_packets(Some(&mut path), 8192, 1392, 0, true, |_, _, _, _| {
            Err(http::Error::Cancelled)
        });
        assert!(!outcome.passed && !path.untested());
        path.stream_ended(8160, &video(6000, 0));
        assert!(!folder.path(HERE).take(4000, unix_seconds()));
    }

    #[test]
    fn a_stream_without_a_picture_or_with_steady_loss_lost_video() {
        for (completed, dropped, lost) in [
            (0, 0, true),
            (0, 40, true),
            (100, 9, false),
            (100, 10, true),
            (990, 10, true),
            (6000, 10, false),
            (6000, 0, false),
        ] {
            assert_eq!(
                lost_video(&video(completed, dropped)),
                lost,
                "{completed} shown, {dropped} lost"
            );
        }
    }

    #[test]
    fn a_path_that_cannot_be_told_from_another_is_always_tested() {
        let here = Path::new(".");
        assert!(JumboPath::new(here, "pc", "pc.local", 2500).is_none());
        assert!(JumboPath::new(here, "", "127.0.0.1", 2500).is_none());
        assert!(
            JumboPath::new(here, "pc", "127.0.0.1", 0).is_none(),
            "Wi-Fi"
        );
        // Windows may or may not tell for loopback.
        #[cfg(not(windows))]
        assert_eq!(
            JumboPath::new(here, "pc", "127.0.0.1", 2500).is_some(),
            cfg!(any(target_os = "linux", target_os = "android"))
        );
    }
}
