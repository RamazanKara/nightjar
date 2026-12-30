//! Stream Doctor's packet trial belongs to one PC on one network. Only a successful
//! comparison goes to disk. A pending test lives for one reconnect in this process.
use super::Session;
use crate::hosts::io::{GuardedJsonFile, dir_lock};
use crate::video::VideoStats;
use nightjar_policy::doctor_v2::{
    Diagnosis,
    packets::{self, Evidence, SMALL, Status, Tick, Window},
};
use nightjar_policy::health::Report;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct PacketPath {
    dir: PathBuf,
    host: String,
    network: String,
    link_mbps: u32,
}

impl PacketPath {
    /// The shell's existing network identity. It is never written in clear.
    pub fn new(dir: &Path, host: &str, network: String, link_mbps: u32) -> Self {
        Self {
            dir: dir.into(),
            host: host.into(),
            network,
            link_mbps,
        }
    }
}

type Key = String;
static HANDOFF: Mutex<BTreeMap<Key, (Instant, Option<Evidence>, Status)>> =
    Mutex::new(BTreeMap::new());

pub(super) struct Trial {
    file: GuardedJsonFile,
    key: Key,
    link: u32,
    start: Option<u64>,
    last: Option<(u64, VideoStats)>,
    window: Window,
    before: Option<Evidence>,
    status: Option<Status>,
    offered: bool,
    moved: bool,
}

impl Trial {
    pub(super) fn start(path: PacketPath, size: &mut i32) -> Option<Self> {
        if path.host.is_empty() || *size != 1392 || path.network.is_empty() {
            return None;
        }
        let key = rubylight_native_api::advice::mark(&["packets", &path.host, &path.network]);
        let file = GuardedJsonFile::new(
            path.dir.join("video_packets.json"),
            dir_lock(&path.dir),
            true,
        );
        let saved = {
            let _guard = file.lock();
            file.read_json_or_default::<BTreeSet<Key>>().contains(&key)
        };
        let mut pending = HANDOFF.lock().unwrap();
        pending.retain(|_, (when, _, _)| when.elapsed() < Duration::from_secs(60));
        let (before, status) = pending
            .remove(&key)
            .map(|(_, b, s)| (b, Some(s)))
            .unwrap_or((None, saved.then_some(Status::Saved)));
        if before.is_some() || saved {
            *size = SMALL;
        }
        Some(Self {
            file,
            key,
            link: path.link_mbps,
            start: None,
            last: None,
            window: Window::default(),
            before,
            status,
            offered: false,
            moved: false,
        })
    }

    fn save(&self, keep: bool) -> bool {
        let _guard = self.file.lock();
        let mut keys: BTreeSet<Key> = self.file.read_json_or_default();
        if keep {
            keys.insert(self.key.clone());
        } else {
            keys.remove(&self.key);
        }
        serde_json::to_vec(&keys).is_ok_and(|bytes| self.file.write_bytes(&bytes).is_ok())
    }

    fn handoff(&self, before: Option<Evidence>, status: Status) {
        HANDOFF
            .lock()
            .unwrap()
            .insert(self.key.clone(), (Instant::now(), before, status));
    }

    fn tick(&mut self, stats: VideoStats, kbps: u32, now: u64) -> bool {
        if self.moved {
            // A successful roam may leave the stream running. Restore Auto exactly once,
            // without attaching a result to the next network.
            if self.status == Some(Status::Watching) {
                self.status = Some(Status::Inconclusive);
                return true;
            }
            return false;
        }
        if !matches!(self.status, None | Some(Status::Watching)) {
            return false;
        }
        let start = *self.start.get_or_insert(now);
        let Some((then, old)) = self.last.replace((now, stats)) else {
            return false;
        };
        let delta = |a: u64, b: u64| a.saturating_sub(b).min(u64::from(u32::MAX)) as u32;
        let completed = delta(stats.frames_completed, old.frames_completed);
        let decoder_drops = delta(stats.decoder_drops, old.decoder_drops);
        // One depacketizer drop can cover a whole burst of missing frame numbers.
        let missing = stats
            .newest_frame
            .saturating_sub(old.newest_frame)
            .saturating_sub(completed);
        let lost = delta(stats.frame_drops, old.frame_drops).max(missing.saturating_sub(1));
        let ms = now.saturating_sub(then).min(u64::from(u32::MAX)) as u32;
        let above_line = self.link > 0 && kbps >= self.link.saturating_mul(1000);
        self.window.push(Tick {
            ms,
            kbps: if above_line { 0 } else { kbps },
            completed,
            lost,
            decoder_drops,
        });
        let Some(before) = self.before else {
            return false;
        };
        let outcome = match self.window.evidence() {
            Some(after) => before.compare(after),
            None if now.saturating_sub(start) >= 35000 => Status::Inconclusive,
            None => return false,
        };
        self.before = None;
        if outcome == Status::Helped && self.save(true) {
            self.status = Some(Status::Helped);
            return false;
        }
        let status = if outcome == Status::Helped {
            Status::Inconclusive
        } else {
            outcome
        };
        self.status = Some(status);
        self.handoff(None, status);
        true
    }
}

impl Session {
    pub(super) fn packet_route_changed(&self) {
        if let Some(t) = self.parts.packet_trial.lock().unwrap().as_mut() {
            t.window = Window::default();
            t.last = None;
            t.before = None;
            t.offered = false;
            t.moved = true;
        }
    }

    /// The size before encryption overhead, for the desktop's statistics and reconnect.
    pub fn uses_small_packets(&self) -> bool {
        self.parts
            .packet_trial
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|t| {
                matches!(
                    t.status,
                    Some(Status::Watching | Status::Helped | Status::Saved)
                )
            })
    }

    /// The Android sampler has no separate copy of the video counters.
    pub fn sample_packets(&self, kbps: u32) -> bool {
        self.parts
            .video_shared
            .as_ref()
            .is_some_and(|video| self.packet_tick(video.stats(), kbps, super::now_us() / 1000))
    }

    /// Called by the once-per-second doctor sampler. True asks the shell to restore Auto.
    pub fn packet_tick(&self, stats: VideoStats, kbps: u32, now_ms: u64) -> bool {
        self.parts
            .packet_trial
            .lock()
            .unwrap()
            .as_mut()
            .is_some_and(|t| t.tick(stats, kbps, now_ms))
    }

    pub fn packet_diagnosis(&self, d: &mut Diagnosis, report: &Report, wireless: bool) {
        let mut trial = self.parts.packet_trial.lock().unwrap();
        let Some(t) = trial.as_mut() else {
            return;
        };
        d.packets = t.status.or_else(|| {
            let evidence = t.window.evidence()?;
            (evidence.repeated_loss() && packets::eligible(d, report, wireless))
                .then_some(Status::Offer)
        });
        t.offered = d.packets == Some(Status::Offer);
    }

    /// The button explicitly says that the picture reconnects. Never change live RTSP settings.
    pub fn change_packets(&self) -> bool {
        let trial = self.parts.packet_trial.lock().unwrap();
        let Some(t) = trial.as_ref() else {
            return false;
        };
        match t.status {
            None if t.offered => {
                let Some(before) = t.window.evidence().filter(|e| e.repeated_loss()) else {
                    return false;
                };
                t.handoff(Some(before), Status::Watching);
                true
            }
            Some(Status::Helped | Status::Saved) => t.save(false),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path(dir: &Path, pc: &str, network: &str) -> PacketPath {
        PacketPath::new(dir, pc, network.into(), 100)
    }
    fn play(trial: &mut Trial, loss: bool, kbps: u32) -> bool {
        let mut stats = VideoStats::default();
        for sec in 0..=15 {
            let lost = if loss && matches!(sec, 4 | 11) { 12 } else { 0 };
            stats.newest_frame += 60;
            stats.frames_completed += 60 - lost;
            stats.frame_drops += lost;
            if trial.tick(stats, kbps, sec * 1000) {
                return true;
            }
        }
        false
    }

    #[test]
    fn trial_failure_rolls_back_once_and_never_persists() {
        let dir = std::env::temp_dir().join(format!("packet-rollback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (rate, status) in [(20000, Status::NoBetter), (10000, Status::Inconclusive)] {
            let open = |size: &mut i32| Trial::start(path(&dir, "rollback", "a"), size).unwrap();
            let mut first = open(&mut 1392);
            assert!(!play(&mut first, true, 20000));
            first.handoff(first.window.evidence(), Status::Watching);
            let mut size = 1392;
            let mut test = open(&mut size);
            assert_eq!(size, SMALL);
            assert!(play(&mut test, true, rate));
            assert!(!test.tick(VideoStats::default(), rate, 17000));
            size = 1392;
            assert_eq!(open(&mut size).status, Some(status));
            assert_eq!(size, 1392);
            assert!(open(&mut size).status.is_none());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn memory_only_affects_auto_on_the_matching_network_and_pc() {
        let dir = std::env::temp_dir().join(format!("packet-memory-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut trial = Trial::start(path(&dir, "pc", "home"), &mut 1392).unwrap();
        assert!(!play(&mut trial, true, 120000));
        assert!(trial.window.evidence().is_none());
        assert!(trial.save(true));
        for (pc, network, expected) in [
            ("pc", "home", SMALL),
            ("pc", "away", 1392),
            ("other", "home", 1392),
        ] {
            let mut size = 1392;
            let _ = Trial::start(path(&dir, pc, network), &mut size);
            assert_eq!(size, expected);
        }
        for mut size in [1024, 1184, 1200, 8192] {
            let before = size;
            assert!(Trial::start(path(&dir, "pc", "home"), &mut size).is_none());
            assert_eq!(size, before);
        }
        assert!(trial.save(false));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
