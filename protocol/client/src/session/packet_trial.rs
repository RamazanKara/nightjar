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
use rubylight_protocol::control::LinkNotice;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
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
/// What a trial leaves for the stream after the reconnect, and when.
type Handoff = (Instant, Option<Evidence>, Status);
static HANDOFF: Mutex<BTreeMap<Key, Handoff>> = Mutex::new(BTreeMap::new());

// Unique across replacement sessions as well as route changes within one session.
fn generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub enum PacketAction {
    Idle,
    Reconnect,
    Write(PacketWrite),
}

pub struct PacketWrite {
    file: GuardedJsonFile,
    key: Key,
    keep: bool,
    moved: Arc<AtomicBool>,
    generation: u64,
}

pub(super) struct Trial {
    generation: u64,
    file: GuardedJsonFile,
    key: Key,
    link: u32,
    limit: Option<LinkNotice>,
    start: Option<u64>,
    last: Option<(u64, VideoStats)>,
    window: Window,
    before: Option<Evidence>,
    status: Option<Status>,
    offered: bool,
    rollback: bool,
    moved: Arc<AtomicBool>,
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
            generation: generation(),
            file,
            key,
            link: path.link_mbps,
            limit: None,
            start: None,
            last: None,
            window: Window::default(),
            before,
            status,
            offered: false,
            rollback: false,
            moved: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(super) fn note_rate(&mut self, notice: LinkNotice) {
        self.limit = notice.limited().then_some(notice);
    }

    fn write(&self, keep: bool) -> PacketWrite {
        PacketWrite {
            file: self.file.clone(),
            key: self.key.clone(),
            keep,
            moved: self.moved.clone(),
            generation: self.generation,
        }
    }
}

impl PacketWrite {
    /// May block on the directory lock or flash. Run outside engine and trial locks.
    pub fn save(&self) -> bool {
        let _guard = self.file.lock();
        let mut keys: BTreeSet<Key> = self.file.read_json_or_default();
        if self.keep {
            if self.moved.load(Ordering::Acquire) {
                return false;
            }
            keys.insert(self.key.clone());
        } else {
            keys.remove(&self.key);
        }
        serde_json::to_vec(&keys).is_ok_and(|bytes| self.file.write_bytes(&bytes).is_ok())
    }
}

impl Trial {
    fn handoff(&self, before: Option<Evidence>, status: Status) {
        HANDOFF
            .lock()
            .unwrap()
            .insert(self.key.clone(), (Instant::now(), before, status));
    }

    fn tick(&mut self, stats: VideoStats, kbps: u32, now: u64) -> PacketAction {
        if self.moved.load(Ordering::Acquire) {
            // A successful roam may leave the stream running. Restore Auto exactly once,
            // without attaching a result to the next network.
            if self.status == Some(Status::Watching) {
                self.rollback = true;
                self.status = Some(Status::Inconclusive);
                return PacketAction::Reconnect;
            }
            return PacketAction::Idle;
        }
        if !matches!(self.status, None | Some(Status::Watching)) {
            return PacketAction::Idle;
        }
        let start = *self.start.get_or_insert(now);
        let Some((then, old)) = self.last.replace((now, stats)) else {
            return PacketAction::Idle;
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
        // Notices use encoder rates (after headroom). Scale the shell's requested
        // rate by the same fraction, preserving zero for an unusable sample.
        let kbps = self.limit.map_or(kbps, |limit| {
            let ceiling = limit.ceiling_kbps.max(1);
            (u64::from(kbps) * u64::from(limit.current_kbps.min(ceiling)) / u64::from(ceiling))
                as u32
        });
        let above_line = self.link > 0 && kbps >= self.link.saturating_mul(1000);
        self.window.push(Tick {
            ms,
            kbps: if above_line { 0 } else { kbps },
            completed,
            lost,
            decoder_drops,
        });
        let Some(before) = self.before else {
            return PacketAction::Idle;
        };
        let outcome = match self.window.evidence() {
            Some(after) => before.compare(after),
            None if now.saturating_sub(start) >= 35000 => Status::Inconclusive,
            None => return PacketAction::Idle,
        };
        self.before = None;
        if outcome == Status::Helped {
            return PacketAction::Write(self.write(true));
        }
        self.restore(outcome);
        PacketAction::Reconnect
    }

    fn restore(&mut self, status: Status) {
        self.rollback = true;
        self.status = Some(status);
        self.handoff(None, status);
    }
}

impl super::shared::Shared {
    pub(super) fn packet_route_changed(&self) {
        if let Some(t) = self.packet_trial.lock().unwrap().as_mut() {
            if t.moved.swap(true, Ordering::AcqRel) {
                return;
            }
            // The previous callback is now stale. Reissue an undelivered rollback
            // on the next sample, without reviving the old path's evidence.
            if t.rollback {
                t.status = Some(Status::Watching);
            }
            t.generation = generation();
            t.window = Window::default();
            t.last = None;
            t.before = None;
            t.offered = false;
            HANDOFF.lock().unwrap().remove(&t.key);
        }
    }
}

impl Session {
    /// The size before encryption overhead, for the desktop's statistics and reconnect.
    pub fn uses_small_packets(&self) -> bool {
        self.parts
            .shared
            .packet_trial
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|t| {
                t.rollback
                    || matches!(
                        t.status,
                        Some(Status::Watching | Status::Helped | Status::Saved)
                    )
            })
    }

    pub fn packet_generation(&self) -> u64 {
        self.parts
            .shared
            .packet_trial
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |t| t.generation)
    }

    /// Android accepts the result only when the foreground activity can act on it.
    pub fn accept_packet_result(&self, generation: u64) -> bool {
        let mut trial = self.parts.shared.packet_trial.lock().unwrap();
        let Some(t) = trial.as_mut().filter(|t| t.generation == generation) else {
            return false;
        };
        t.rollback = false;
        true
    }

    /// The Android sampler has no separate copy of the video counters.
    pub fn sample_packets(&self, generation: u64, kbps: u32) -> PacketAction {
        self.parts
            .video_shared
            .as_ref()
            .map_or(PacketAction::Idle, |video| {
                self.packet_sample(
                    Some(generation),
                    video.stats(),
                    kbps,
                    super::now_us() / 1000,
                )
            })
    }

    fn packet_sample(
        &self,
        generation: Option<u64>,
        stats: VideoStats,
        kbps: u32,
        now_ms: u64,
    ) -> PacketAction {
        self.parts
            .shared
            .packet_trial
            .lock()
            .unwrap()
            .as_mut()
            .filter(|t| generation.is_none_or(|g| g == t.generation))
            .map_or(PacketAction::Idle, |t| t.tick(stats, kbps, now_ms))
    }

    /// Ignore stale completions, including a write started before a roam.
    pub fn packet_written(&self, write: PacketWrite, ok: bool) -> bool {
        let mut trial = self.parts.shared.packet_trial.lock().unwrap();
        let Some(t) = trial.as_mut().filter(|t| t.generation == write.generation) else {
            return false;
        };
        if !write.keep {
            return ok;
        }
        if ok {
            t.status = Some(Status::Helped);
        } else {
            t.restore(Status::Inconclusive);
        }
        !ok
    }

    fn finish_packets(&self, action: PacketAction) -> bool {
        match action {
            PacketAction::Idle => false,
            PacketAction::Reconnect => true,
            PacketAction::Write(w) => {
                let ok = w.save();
                self.packet_written(w, ok)
            }
        }
    }

    pub fn packet_tick(&self, stats: VideoStats, kbps: u32, now_ms: u64) -> bool {
        let reconnect = self.finish_packets(self.packet_sample(None, stats, kbps, now_ms));
        if reconnect {
            // Desktop and TV consume the request synchronously.
            self.accept_packet_result(self.packet_generation());
        }
        reconnect
    }

    pub fn packet_diagnosis(&self, d: &mut Diagnosis, report: &Report, wireless: bool) {
        let mut trial = self.parts.shared.packet_trial.lock().unwrap();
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
        self.finish_packets(self.packet_change())
    }

    pub fn packet_change(&self) -> PacketAction {
        let trial = self.parts.shared.packet_trial.lock().unwrap();
        let Some(t) = trial.as_ref() else {
            return PacketAction::Idle;
        };
        match t.status {
            None if t.offered => {
                let Some(before) = t.window.evidence().filter(|e| e.repeated_loss()) else {
                    return PacketAction::Idle;
                };
                t.handoff(Some(before), Status::Watching);
                PacketAction::Reconnect
            }
            Some(Status::Helped | Status::Saved) => PacketAction::Write(t.write(false)),
            _ => PacketAction::Idle,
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
            if matches!(trial.tick(stats, kbps, sec * 1000), PacketAction::Reconnect) {
                return true;
            }
        }
        false
    }

    #[test]
    fn host_rate_cut_cannot_make_small_packets_look_better() {
        use rubylight_protocol::control::{LinkReason, LinkState};

        let dir = std::env::temp_dir().join(format!("packet-rate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |size: &mut i32| Trial::start(path(&dir, "rate", "a"), size).unwrap();
        let limited = LinkNotice {
            state: LinkState::Limited,
            reason: LinkReason::Network,
            ceiling_kbps: 48_000,
            current_kbps: 24_000,
        };
        let mut first = open(&mut 1392);
        first.note_rate(limited);
        first.note_rate(LinkNotice {
            state: LinkState::Full,
            reason: LinkReason::None,
            current_kbps: 48_000,
            ..limited
        });
        assert!(!play(&mut first, true, 60_000));
        first.handoff(first.window.evidence(), Status::Watching);
        let mut size = 1392;
        let mut test = open(&mut size);
        assert_eq!(size, SMALL);
        test.note_rate(limited);
        assert!(play(&mut test, false, 60_000));
        size = 1392;
        assert_eq!(open(&mut size).status, Some(Status::Inconclusive));
        assert_eq!(size, 1392);
        std::fs::remove_dir_all(dir).unwrap();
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
            assert!(matches!(
                test.tick(VideoStats::default(), rate, 17000),
                PacketAction::Idle
            ));
            size = 1392;
            assert_eq!(open(&mut size).status, Some(status));
            assert_eq!(size, 1392);
            assert!(open(&mut size).status.is_none());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn failed_packet_write_and_late_completion_after_replacement() {
        struct Quiet;
        impl super::super::Listener for Quiet {}
        let dir = std::env::temp_dir().join(format!("packet-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || {
            let parts = super::super::shared::Parts::new(std::sync::Arc::new(Quiet), false, false);
            let mut t = Trial::start(path(&dir, "write", "a"), &mut 1392).unwrap();
            t.status = Some(Status::Watching);
            *parts.shared.packet_trial.lock().unwrap() = Some(t);
            Session { parts }
        };
        let original = open();
        let write = || {
            original
                .parts
                .shared
                .packet_trial
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .write(true)
        };
        let late = write();
        let replacement = open();
        assert_ne!(
            original.packet_generation(),
            replacement.packet_generation()
        );
        assert!(!replacement.packet_written(late, false));
        // A directory in place of the store makes even a privileged write fail.
        std::fs::create_dir(dir.join("video_packets.json")).unwrap();
        let failed = write();
        assert!(!failed.save());
        assert!(original.packet_written(failed, false));
        assert_eq!(
            Trial::start(path(&dir, "write", "a"), &mut 1392)
                .unwrap()
                .status,
            Some(Status::Inconclusive)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pending_route_poll_discards_the_comparison_and_its_write_once() {
        struct Quiet;
        impl super::super::Listener for Quiet {}
        let dir = std::env::temp_dir().join(format!("packet-poll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let parts = super::super::shared::Parts::new(Arc::new(Quiet), false, false);
        let mut t = Trial::start(path(&dir, "poll", "a"), &mut 1392).unwrap();
        assert!(!play(&mut t, true, 20000));
        t.before = t.window.evidence();
        t.status = Some(Status::Watching);
        let delayed = t.write(true);
        *parts.shared.packet_trial.lock().unwrap() = Some(t);
        let session = Session { parts };
        let initial = session.packet_generation();
        super::super::roam::pending_poll_move(&session.parts.shared, || {
            assert_eq!(session.packet_generation(), initial);
        });
        assert_ne!(session.packet_generation(), initial);
        assert!(!delayed.save());
        assert!(session.packet_tick(Default::default(), 20000, 0));
        assert!(!session.packet_tick(Default::default(), 20000, 1000));
        assert!(!dir.join("video_packets.json").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rollback_waiting_for_foreground_survives_a_poll_move() {
        struct Quiet;
        impl super::super::Listener for Quiet {}
        let dir = std::env::temp_dir().join(format!("packet-return-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let parts = super::super::shared::Parts::new(Arc::new(Quiet), false, false);
        let mut t = Trial::start(path(&dir, "return", "a"), &mut 1392).unwrap();
        assert!(!play(&mut t, true, 20000));
        t.before = t.window.evidence();
        t.status = Some(Status::Watching);
        *parts.shared.packet_trial.lock().unwrap() = Some(t);
        let session = Session { parts };
        let old = session.packet_generation();
        let tick = |ms| {
            session.packet_sample(
                Some(session.packet_generation()),
                Default::default(),
                20000,
                ms,
            )
        };
        assert!(matches!(tick(36000), PacketAction::Reconnect));
        assert!(session.uses_small_packets());
        // Home holds the result, then the poll changes paths before delivery.
        super::super::roam::pending_poll_move(&session.parts.shared, || {});
        assert!(!session.accept_packet_result(old));
        assert!(matches!(
            session.packet_sample(Some(old), Default::default(), 20000, 36500),
            PacketAction::Idle
        ));
        assert!(matches!(tick(37000), PacketAction::Reconnect));
        assert!(session.accept_packet_result(session.packet_generation()));
        assert!(matches!(tick(38000), PacketAction::Idle));
        assert!(!dir.join("video_packets.json").exists());
        assert!(
            !Trial::start(path(&dir, "return", "b"), &mut 1392)
                .unwrap()
                .rollback
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn memory_only_affects_auto_on_the_matching_network_and_pc() {
        let dir = std::env::temp_dir().join(format!("packet-memory-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut trial = Trial::start(path(&dir, "pc", "home"), &mut 1392).unwrap();
        assert!(!play(&mut trial, true, 120000));
        assert!(trial.window.evidence().is_none());
        assert!(trial.write(true).save());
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
        assert!(trial.write(false).save());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
