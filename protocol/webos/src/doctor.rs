//! What the PC knows of the running stream (feature `stream.doctor_v2`), kept as the desktop keeps
//! it (`desktop-media/src/stream/doctor_v2.rs`): read only while the Control Center's cards or the
//! Stream Doctor are open, shown as lines on the Control Center's first page beside what the TV
//! itself knows is wrong, and handed to the Stream Doctor, whose lower bitrate the PC then tries
//! and takes back itself.

use std::time::{Duration, Instant};

use nightjar_core::http::HostClient;
use nightjar_desktop_config::strings::{en, tr};
use nightjar_desktop_ui::ui::doctor_card::copy;
use nightjar_policy::stream_problems::{self, Uses};
use rubylight_native_api::doctor::{
    ActiveTrial, DoctorAction, DoctorSnapshot, HostProblem, RemedyId,
};

use crate::power::native_error;

/// How often the open Stream Doctor reads the PC, as on the desktop.
pub const CARD_EVERY: Duration = Duration::from_secs(1);
/// How often the Control Center's cards read it.
pub const PROBLEMS_EVERY: Duration = Duration::from_millis(stream_problems::READ_EVERY_MS);

/// The TV refuses the stream's sound (`MediaShared::sound_refused`).
const SOUND_REFUSED: &str = en(
    "The TV isn’t playing the stream’s sound. Choose Reconnect to start the stream again. The game keeps running on the PC.",
);

/// What came back from the PC.
pub enum DoctorAnswer {
    Read(Result<Box<DoctorSnapshot>, String>),
    /// The lower bitrate was tried, or taken back.
    Applied {
        undo: bool,
        result: Result<Box<DoctorSnapshot>, String>,
    },
}

/// One read, on a worker.
pub fn read(client: &HostClient) -> DoctorAnswer {
    DoctorAnswer::Read(
        client
            .stream_doctor()
            .map(Box::new)
            .map_err(|e| e.to_string()),
    )
}

/// Tries the PC's lower bitrate, or takes `undo` (a trial's id) back, on a worker.
pub fn step(client: &HostClient, undo: Option<String>) -> DoctorAnswer {
    let taken_back = undo.is_some();
    let action = if taken_back {
        DoctorAction::Undo
    } else {
        DoctorAction::Apply
    };
    DoctorAnswer::Applied {
        undo: taken_back,
        result: client
            .stream_doctor_apply(action, RemedyId::BitrateStepdown, undo)
            .map(Box::new)
            .map_err(|e| native_error(&e)),
    }
}

/// The PC's side of the Stream Doctor for one stream.
#[derive(Default)]
pub struct Doctor {
    asked: Option<Instant>,
    reading: bool,
    overtaken: bool,
    /// The lower bitrate or its undo is on its way.
    applying: bool,
    snapshot: Option<Box<DoctorSnapshot>>,
    /// When the snapshot came.
    heard: Option<Instant>,
    /// The last read's failure, logged once.
    failed: Option<String>,
}

impl Doctor {
    /// Whether a read is due at `now`; marks it as out when it is.
    pub fn start_read(&mut self, every: Duration, now: Instant) -> bool {
        let recent = self
            .asked
            .is_some_and(|at| now.saturating_duration_since(at) < every);
        if self.reading || recent {
            return false;
        }
        self.asked = Some(now);
        self.reading = true;
        true
    }

    /// Whether a step may go out now; marks it as out when it may.
    pub fn start_step(&mut self) -> bool {
        !std::mem::replace(&mut self.applying, true)
    }

    pub fn applying(&self) -> bool {
        self.applying
    }

    /// Takes the PC's answer: the bitrate a step left the stream with, or why there was none.
    pub fn answered(&mut self, answer: DoctorAnswer, now: Instant) -> Option<Result<u32, String>> {
        match answer {
            DoctorAnswer::Read(result) => {
                self.reading = false;
                if std::mem::take(&mut self.overtaken) {
                    return None;
                }
                match result {
                    Ok(snapshot) => {
                        self.failed = None;
                        self.hear(snapshot, now);
                    }
                    Err(error) => {
                        if self.failed.as_ref() != Some(&error) {
                            crate::logf!("stream doctor: the PC did not answer: {error}");
                        }
                        self.failed = Some(error);
                    }
                }
                None
            }
            DoctorAnswer::Applied { undo, result } => {
                self.applying = false;
                let snapshot = match result {
                    Ok(snapshot) => snapshot,
                    Err(error) => return Some(Err(error)),
                };
                // Keep one read in flight, but poll again as soon as the old answer drains.
                self.overtaken = self.reading;
                self.asked = None;
                let kbps = if undo {
                    snapshot.encoder.as_ref().map(|e| e.live_bitrate_kbps)
                } else {
                    lowered(&snapshot).map(|trial| trial.applied_value)
                };
                self.hear(snapshot, now);
                kbps.filter(|kbps| *kbps > 0).map(Ok)
            }
        }
    }

    fn hear(&mut self, snapshot: Box<DoctorSnapshot>, now: Instant) {
        self.snapshot = Some(snapshot);
        self.heard = Some(now);
    }

    pub fn snapshot(&self) -> Option<&DoctorSnapshot> {
        self.snapshot.as_deref()
    }

    /// The problems of the PC's last answer in the parts this TV uses; none once it is old.
    pub fn problems(&self, uses: Uses, now: Instant) -> Vec<HostProblem> {
        let fresh = self.heard.is_some_and(|at| {
            now.saturating_duration_since(at) < Duration::from_millis(stream_problems::FRESH_MS)
        });
        match self.snapshot() {
            Some(snapshot) if fresh => stream_problems::shown(&snapshot.problems, uses),
            _ => Vec::new(),
        }
    }

    /// This TV owns the stream: always so unless the PC knows it and names another device.
    pub fn owner(&self) -> bool {
        self.snapshot()
            .is_none_or(|host| !host.session_active || host.caller_is_owner)
    }

    /// Whether the Doctor may offer a lower bitrate: a PC with the Doctor decides that itself, any
    /// other changes it mid-stream or not (`runtime_bitrate`).
    pub fn lowers_bitrate(&self, runtime_bitrate: bool) -> bool {
        let offered = self.snapshot().and_then(|host| {
            host.eligible_remedies
                .iter()
                .find(|remedy| remedy.id == RemedyId::BitrateStepdown)
        });
        !self.applying
            && match offered {
                Some(remedy) => remedy.configurable,
                None => runtime_bitrate && self.undo().is_none(),
            }
    }

    /// The bitrate the PC's encoder runs at, 0 while unknown.
    pub fn live_kbps(&self) -> u32 {
        self.snapshot()
            .and_then(|host| host.encoder.as_ref())
            .map_or(0, |encoder| encoder.live_bitrate_kbps)
    }

    /// The trial Undo takes back on the PC, while it can.
    pub fn undo(&self) -> Option<&str> {
        self.snapshot()
            .and_then(lowered)
            .filter(|trial| trial.can_undo)
            .map(|trial| trial.trial_id.as_str())
    }

    /// Something else changed the bitrate since the PC's trial, which can no longer be undone.
    pub fn replaced(&self) -> bool {
        self.snapshot()
            .and_then(lowered)
            .is_some_and(|trial| !trial.can_undo)
    }
}

fn lowered(host: &DoctorSnapshot) -> Option<&ActiveTrial> {
    host.active_trials
        .iter()
        .find(|trial| trial.remedy == RemedyId::BitrateStepdown)
}

/// What the TV itself knows is wrong with the stream.
#[derive(Default)]
pub struct Here {
    /// The TV takes no pictures: what it says about that.
    pub picture: Option<&'static str>,
    /// The TV refuses the sound.
    pub sound_refused: bool,
    /// A controller is connected, but Controllers is Off for this stream: where that was chosen.
    pub controllers_off: Option<String>,
}

/// The lines at the top of the Control Center's first page, and whether Reconnect goes with them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Problems {
    pub lines: Vec<String>,
    pub reconnect: bool,
    /// What the PC says, for the light (`center::Vitals::new`).
    pub pc: Vec<HostProblem>,
}

/// What is wrong with the stream: what the TV knows first, then what the PC says.
pub fn problems(here: Here, pc: &[HostProblem]) -> Problems {
    let reconnect =
        here.picture.is_some() || here.sound_refused || stream_problems::reconnect_helps(pc);
    // The TV refuses the sound with the picture: one line says it.
    let sound = (here.sound_refused && here.picture.is_none()).then(|| tr(SOUND_REFUSED));
    let lines = [here.picture, sound]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .chain(here.controllers_off)
        .chain(
            pc.iter()
                .filter_map(|&problem| copy::problem(problem))
                .map(str::to_owned),
        )
        .collect();
    Problems {
        lines,
        reconnect,
        pc: pc.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER: Uses = Uses {
        picture: true,
        sound: true,
        input: true,
        controller: true,
    };

    fn snapshot(rest: &str) -> Box<DoctorSnapshot> {
        Box::new(
            serde_json::from_str(&format!(
                r#"{{"schema_version":1,"session_active":true,"window_seconds":30,"host_stages":null,"encoder":{{"backend":"amf","codec":"hevc","hdr":false,"width":3840,"height":2160,"fps":60,"live_bitrate_kbps":40000,"fec_percent":10}},{rest}}}"#
            ))
            .unwrap(),
        )
    }

    #[test]
    fn the_pc_is_read_only_so_often_and_one_read_at_a_time() {
        let mut doctor = Doctor::default();
        let start = Instant::now();
        assert!(doctor.start_read(PROBLEMS_EVERY, start));
        let later = start + PROBLEMS_EVERY * 2;
        assert!(!doctor.start_read(PROBLEMS_EVERY, later), "one is out");
        assert!(
            doctor
                .answered(DoctorAnswer::Read(Err("no answer".into())), later)
                .is_none(),
            "a failed read is no toast"
        );
        assert!(!doctor.start_read(PROBLEMS_EVERY, start + CARD_EVERY));
        assert!(doctor.start_read(CARD_EVERY, start + CARD_EVERY));
    }

    #[test]
    fn the_pcs_problems_show_until_its_answer_is_old() {
        let mut doctor = Doctor::default();
        let now = Instant::now();
        assert!(doctor.problems(PLAYER, now).is_empty());
        let heard = snapshot(
            r#""caller_is_owner":true,"problems":["sound_stopped","controller_driver","input_blocked"]"#,
        );
        doctor.answered(DoctorAnswer::Read(Ok(heard)), now);
        let shown = doctor.problems(PLAYER, now);
        assert_eq!(
            shown,
            [HostProblem::SoundStopped, HostProblem::ControllerDriver]
        );
        let page = problems(Here::default(), &shown);
        assert_eq!(page.lines.len(), 2);
        assert!(page.reconnect);
        assert_eq!(page.pc, shown, "for the light");
        let without_controller = Uses {
            controller: false,
            ..PLAYER
        };
        assert_eq!(
            doctor.problems(without_controller, now),
            [HostProblem::SoundStopped, HostProblem::InputBlocked]
        );
        let old = now + Duration::from_millis(stream_problems::FRESH_MS);
        assert!(doctor.problems(PLAYER, old).is_empty());
    }

    #[test]
    fn what_the_tv_knows_comes_first_and_offers_a_reconnect_where_one_helps() {
        assert_eq!(problems(Here::default(), &[]), Problems::default());
        let stalled = Here {
            picture: Some("no picture"),
            sound_refused: true,
            controllers_off: None,
        };
        let page = problems(stalled, &[HostProblem::InputBlocked]);
        assert_eq!(page.lines[0], "no picture");
        assert_eq!(page.lines.len(), 2, "the sound follows from the picture");
        assert!(page.reconnect);
        let silent = Here {
            sound_refused: true,
            ..Here::default()
        };
        assert_eq!(
            problems(silent, &[]),
            Problems {
                lines: vec![SOUND_REFUSED.to_owned()],
                reconnect: true,
                ..Problems::default()
            }
        );
        let off = Here {
            controllers_off: Some("Controllers is Off".into()),
            ..Here::default()
        };
        let page = problems(off, &[HostProblem::InputBlocked]);
        assert_eq!(page.lines[0], "Controllers is Off");
        assert!(!page.reconnect, "a new stream would meet the same");
    }

    fn trial(can_undo: bool) -> Box<DoctorSnapshot> {
        let mut host = snapshot(&format!(
            r#""caller_is_owner":true,"active_trials":[{{"trial_id":"t1","remedy":"bitrate_stepdown","applied_value":32000,"previous_value":40000,"can_undo":{can_undo}}}],"eligible_remedies":[{{"id":"bitrate_stepdown","configurable":false,"reason":"trial_active"}}]"#
        ));
        host.encoder.as_mut().unwrap().live_bitrate_kbps = 32000;
        host
    }

    #[test]
    fn reopening_the_card_after_apply_or_undo_discards_the_old_grid_read() {
        for undo in [false, true] {
            let now = Instant::now();
            let mut doctor = Doctor::default();
            let ready = snapshot(r#""caller_is_owner":true"#);
            let (old, new) = if undo {
                (trial(true), ready)
            } else {
                (ready, trial(true))
            };
            assert!(doctor.start_read(PROBLEMS_EVERY, now));
            assert!(doctor.start_step());
            doctor.answered(
                DoctorAnswer::Applied {
                    undo,
                    result: Ok(new),
                },
                now,
            );
            assert!(!doctor.start_read(CARD_EVERY, now));
            doctor.answered(DoctorAnswer::Read(Ok(old)), now + Duration::from_millis(1));
            assert_eq!(doctor.heard, Some(now));
            assert_eq!(doctor.live_kbps(), if undo { 40000 } else { 32000 });
            assert_eq!(doctor.undo(), (!undo).then_some("t1"));
            assert!(doctor.start_read(CARD_EVERY, now + Duration::from_millis(1)));
        }
    }

    #[test]
    fn a_failed_step_keeps_the_pending_read_and_its_schedule() {
        for undo in [false, true] {
            let now = Instant::now();
            let mut doctor = Doctor::default();
            assert!(doctor.start_read(CARD_EVERY, now));
            assert!(doctor.start_step());
            doctor.answered(
                DoctorAnswer::Applied {
                    undo,
                    result: Err("busy".into()),
                },
                now,
            );
            doctor.answered(DoctorAnswer::Read(Ok(trial(true))), now);
            assert_eq!(doctor.undo(), Some("t1"));
            assert!(!doctor.start_read(CARD_EVERY, now));
        }
    }

    #[test]
    fn a_pc_with_the_doctor_tries_the_lower_bitrate_itself_and_takes_it_back() {
        let mut doctor = Doctor::default();
        let now = Instant::now();
        // Without an answer the TV's own step stays.
        assert!(doctor.lowers_bitrate(true) && !doctor.lowers_bitrate(false));
        assert!(doctor.owner());

        let ready = snapshot(
            r#""caller_is_owner":true,"eligible_remedies":[{"id":"bitrate_stepdown","configurable":true}]"#,
        );
        doctor.answered(DoctorAnswer::Read(Ok(ready)), now);
        assert!(doctor.lowers_bitrate(false), "the PC decides");
        assert_eq!((doctor.live_kbps(), doctor.undo()), (40000, None));

        assert!(doctor.start_step());
        assert!(!doctor.start_step(), "one step at a time");
        assert!(!doctor.lowers_bitrate(true));
        let lowered = DoctorAnswer::Applied {
            undo: false,
            result: Ok(trial(true)),
        };
        assert_eq!(doctor.answered(lowered, now), Some(Ok(32000)));
        assert_eq!(doctor.undo(), Some("t1"));
        assert!(!doctor.lowers_bitrate(true) && !doctor.replaced());

        doctor.answered(DoctorAnswer::Read(Ok(trial(false))), now);
        assert!(doctor.undo().is_none() && doctor.replaced());

        assert!(doctor.start_step());
        let back = DoctorAnswer::Applied {
            undo: true,
            result: Ok(snapshot(r#""caller_is_owner":true"#)),
        };
        assert_eq!(doctor.answered(back, now), Some(Ok(40000)));
        assert!(doctor.start_step(), "an answer frees the next step");
        let refused = DoctorAnswer::Applied {
            undo: false,
            result: Err("Not now.".into()),
        };
        assert_eq!(doctor.answered(refused, now), Some(Err("Not now.".into())));
    }

    #[test]
    fn a_guest_is_not_the_streams_owner() {
        let mut doctor = Doctor::default();
        let guest = snapshot(r#""caller_is_owner":false"#);
        doctor.answered(DoctorAnswer::Read(Ok(guest)), Instant::now());
        assert!(!doctor.owner());
    }
}
