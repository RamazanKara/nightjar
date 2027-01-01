//! Packet trial actions for the running session.
use super::{PacketAction, PacketWrite, Session};
use crate::video::VideoStats;
use nightjar_policy::doctor_v2::Diagnosis;
use nightjar_policy::health::Report;

impl Session {
    /// The size before encryption overhead, for the desktop's statistics and reconnect.
    pub fn uses_small_packets(&self) -> bool {
        self.parts.shared.uses_small_packets()
    }

    pub fn packet_generation(&self) -> u64 {
        self.parts.shared.packet_generation()
    }

    /// Android accepts the result only when the foreground activity can act on it.
    pub fn accept_packet_result(&self, generation: u64) -> bool {
        self.parts.shared.accept_packet_result(generation)
    }

    /// The Android sampler has no separate copy of the video counters.
    pub fn sample_packets(&self, generation: u64, kbps: u32) -> PacketAction {
        self.parts
            .video_shared
            .as_ref()
            .map_or(PacketAction::Idle, |video| {
                self.parts.shared.packet_sample(
                    Some(generation),
                    video.stats(),
                    kbps,
                    super::now_us() / 1000,
                )
            })
    }

    #[cfg(test)]
    fn packet_sample(
        &self,
        generation: Option<u64>,
        stats: VideoStats,
        kbps: u32,
        now_ms: u64,
    ) -> PacketAction {
        self.parts.shared.packet_sample(generation, stats, kbps, now_ms)
    }

    /// Ignore stale completions, including a write started before a roam.
    pub fn packet_written(&self, write: PacketWrite, ok: bool) -> bool {
        self.parts.shared.packet_written(write, ok)
    }

    pub fn packet_tick(&self, stats: VideoStats, kbps: u32, now_ms: u64) -> bool {
        self.parts.shared.packet_tick(stats, kbps, now_ms)
    }

    pub fn packet_diagnosis(&self, d: &mut Diagnosis, report: &Report, wireless: bool) {
        self.parts.shared.packet_diagnosis(d, report, wireless)
    }

    /// The button explicitly says that the picture reconnects. Never change live RTSP settings.
    pub fn change_packets(&self) -> bool {
        self.parts.shared.change_packets()
    }

    pub fn packet_change(&self) -> PacketAction {
        self.parts.shared.packet_change()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::packet_trial::{Trial, tests::{path, play}};
    use nightjar_policy::doctor_v2::packets::Status;
    use std::sync::Arc;

    #[test]
    fn failed_packet_write_and_late_completion_after_replacement() {
        struct Quiet;
        impl super::super::Listener for Quiet {}
        let dir = std::env::temp_dir().join(format!("packet-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || {
            let parts = super::super::Parts::new(std::sync::Arc::new(Quiet), false, false);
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
        let parts = super::super::Parts::new(Arc::new(Quiet), false, false);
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
        let parts = super::super::Parts::new(Arc::new(Quiet), false, false);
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
}
