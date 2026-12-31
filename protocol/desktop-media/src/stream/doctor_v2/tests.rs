//! The doctor's reads of the host only while it is open and offered, where each pick goes, and
//! the undos: the host's by its trial, the resolution's for this stream only.
use super::*;
use rubylight_native_api::doctor::{ActiveTrial, EligibleRemedy, EncoderFacts, HostProblem};
use rubylight_native_api::error::{ApiError, ErrorCode};

const MODE: Reconfigure = Reconfigure {
    width: 2560,
    height: 1440,
    fps_millihz: 120_000,
};

fn snapshot(configurable: bool, trials: Vec<ActiveTrial>) -> DoctorSnapshot {
    DoctorSnapshot {
        schema_version: 1,
        session_active: true,
        caller_is_owner: true,
        window_seconds: 30,
        encoder: Some(EncoderFacts {
            backend: "amf".into(),
            codec: "hevc".into(),
            hdr: false,
            width: 2560,
            height: 1440,
            fps: 120,
            live_bitrate_kbps: 45_000,
            fec_percent: 20,
        }),
        host_stages: None,
        active_trials: trials,
        eligible_remedies: vec![EligibleRemedy {
            id: RemedyId::BitrateStepdown,
            configurable,
            target_kbps: configurable.then_some(36_000),
            display: None,
            reason: (!configurable).then(|| "trial_active".into()),
            message: None,
        }],
        problems: Vec::new(),
    }
}

fn trial(can_undo: bool) -> ActiveTrial {
    ActiveTrial {
        trial_id: "t-3".into(),
        remedy: RemedyId::BitrateStepdown,
        applied_value: 36_000,
        previous_value: 45_000,
        can_undo,
    }
}

/// Frames of an open card, 16 ms apart, for `seconds`: how many reads they started. A read is
/// answered `answer_after` frames after it went out.
fn reads(offered: bool, seconds: u64, answer_after: u32) -> u32 {
    let mut poll = Poll::default();
    let start = Instant::now();
    let (mut started, mut waiting) = (0, None);
    for frame in 0..seconds * 1000 / 16 {
        let now = start + Duration::from_millis(frame * 16);
        if waiting == Some(0) {
            poll.answered();
            waiting = None;
        }
        waiting = waiting.map(|left: u32| left - 1);
        if poll.read(offered, now, || started += 1) {
            waiting = Some(answer_after);
        }
    }
    started
}

#[test]
fn a_host_without_the_doctor_is_never_asked() {
    assert_eq!(reads(false, 30, 1), 0);
}

#[test]
fn an_open_card_asks_once_a_second_and_never_twice_at_once() {
    // Answered within a frame: one read a second.
    assert_eq!(reads(true, 10, 1), 10);
    // An answer that takes three seconds holds the next read until it comes.
    assert_eq!(reads(true, 10, 3000 / 16), 4);
}

#[test]
fn a_closed_card_asks_nothing() {
    // The card reads only while it is drawn: frames that do not draw it never call `read`, and
    // the first frame it is drawn again reads at once.
    let mut poll = Poll::default();
    let start = Instant::now();
    let mut started = 0;
    assert!(poll.read(true, start, || started += 1));
    poll.answered();
    // Closed for a minute: nothing is called.
    let reopened = start + Duration::from_secs(60);
    assert!(poll.read(true, reopened, || started += 1));
    assert_eq!(started, 2);
}

#[test]
fn each_remedy_goes_its_own_way() {
    let doctor = DoctorV2::default();
    let on_host = Remedy::BitrateStepdown {
        target_kbps: 36_000,
        on_host: true,
    };
    let classic = Remedy::BitrateStepdown {
        target_kbps: 36_000,
        on_host: false,
    };
    let smaller = Remedy::ResolutionStepdown {
        width: 2176,
        height: 1224,
        upscaler: policy::RecommendedUpscaler::Fsr1,
    };
    assert_eq!(
        doctor.step(Pick::Apply(on_host), MODE, TrialOffer::None),
        Some(Step::HostApply(RemedyId::BitrateStepdown))
    );
    assert_eq!(
        doctor.step(Pick::Apply(Remedy::WifiKeepAwake), MODE, TrialOffer::None),
        Some(Step::HostApply(RemedyId::WifiKeepAwake))
    );
    assert_eq!(
        doctor.step(Pick::Apply(classic), MODE, TrialOffer::Try),
        Some(Step::Trial(TrialOffer::Try))
    );
    // The classic trial no longer offered (automatic bitrate started meanwhile): nothing runs.
    assert_eq!(
        doctor.step(Pick::Apply(classic), MODE, TrialOffer::None),
        None
    );
    let request = Reconfigure {
        width: 2176,
        height: 1224,
        fps_millihz: 120_000,
    };
    assert_eq!(
        doctor.step(Pick::Apply(smaller), MODE, TrialOffer::None),
        Some(Step::Mode(request))
    );
    // The classic trial's undo when the host has no trial of its own.
    assert_eq!(
        doctor.step(Pick::UndoBitrate, MODE, TrialOffer::Undo),
        Some(Step::Trial(TrialOffer::Undo))
    );
    assert_eq!(doctor.step(Pick::UndoBitrate, MODE, TrialOffer::None), None);
}

#[test]
fn the_hosts_trial_is_undone_by_its_id_only_while_it_may_be() {
    let mut doctor = DoctorV2 {
        snapshot: Some(snapshot(false, vec![trial(true)])),
        ..DoctorV2::default()
    };
    assert_eq!(
        doctor.step(Pick::UndoBitrate, MODE, TrialOffer::None),
        Some(Step::HostUndo(RemedyId::BitrateStepdown, "t-3".into()))
    );
    assert!(!doctor.replaced());
    // The player changed the bitrate since: Undo would clobber it, so there is none.
    doctor.snapshot = Some(snapshot(false, vec![trial(false)]));
    assert_eq!(doctor.host_trial(), None);
    assert!(doctor.replaced());
    assert_eq!(doctor.step(Pick::UndoBitrate, MODE, TrialOffer::None), None);
}

#[test]
fn wifi_keepawake_trial_offers_apply_and_undo_independently_of_bitrate() {
    let mut snap = snapshot(true, Vec::new());
    snap.eligible_remedies.push(EligibleRemedy {
        id: RemedyId::WifiKeepAwake,
        configurable: true,
        target_kbps: None,
        display: None,
        reason: None,
        message: None,
    });
    let mut doctor = DoctorV2 {
        snapshot: Some(snap),
        ..DoctorV2::default()
    };
    let can = doctor.abilities(TrialOffer::None, true, false, 40_000, false);
    assert!(
        can.wifi_keepawake && !can.bitrate,
        "keep-awake stays offered even when automatic bitrate owns the bitrate"
    );
    let mut active_snap = snapshot(
        true,
        vec![ActiveTrial {
            trial_id: "t-ka-1".into(),
            remedy: RemedyId::WifiKeepAwake,
            applied_value: 2,
            previous_value: 0,
            can_undo: true,
        }],
    );
    active_snap.eligible_remedies.push(EligibleRemedy {
        id: RemedyId::WifiKeepAwake,
        configurable: false,
        target_kbps: None,
        display: None,
        reason: Some("already_active".into()),
        message: None,
    });
    doctor.snapshot = Some(active_snap);
    assert_eq!(doctor.host_keepawake_trial(), Some("t-ka-1"));
    assert_eq!(
        doctor.step(Pick::UndoWifiKeepAwake, MODE, TrialOffer::None),
        Some(Step::HostUndo(RemedyId::WifiKeepAwake, "t-ka-1".into()))
    );
    assert!(
        !doctor
            .abilities(TrialOffer::None, false, false, 40_000, false)
            .wifi_keepawake
    );
}

#[test]
fn a_resolution_step_down_is_undone_to_the_size_before_the_first() {
    let mut doctor = DoctorV2::default();
    let first = Reconfigure {
        width: 2176,
        height: 1224,
        ..MODE
    };
    let second = Reconfigure {
        width: 1920,
        height: 1080,
        ..MODE
    };
    doctor.resized(MODE, first);
    assert_eq!(doctor.resize_undo(first), Some(MODE));
    doctor.resized(first, second);
    assert_eq!(
        doctor.step(Pick::UndoResolution, second, TrialOffer::None),
        Some(Step::Mode(MODE))
    );
    // At another rate since: the size comes back at the rate the stream has now.
    let slower = Reconfigure {
        fps_millihz: 60_000,
        ..second
    };
    assert_eq!(
        doctor.resize_undo(slower),
        Some(Reconfigure {
            fps_millihz: 60_000,
            ..MODE
        })
    );
    // The player chose another size: Undo would undo theirs, so there is none.
    let theirs = Reconfigure {
        width: 1600,
        height: 900,
        ..MODE
    };
    assert_eq!(
        doctor.step(Pick::UndoResolution, theirs, TrialOffer::None),
        None
    );
    doctor.resize_undone();
    assert_eq!(doctor.resize_undo(second), None);
}

#[test]
fn a_new_stream_starts_without_the_last_ones_undo() {
    // A reconnect builds a new stream, and with it a new doctor.
    let mut before = DoctorV2::default();
    before.resized(
        MODE,
        Reconfigure {
            width: 1920,
            height: 1080,
            ..MODE
        },
    );
    let after = DoctorV2::default();
    let asked = Reconfigure {
        width: 1920,
        height: 1080,
        ..MODE
    };
    assert!(before.resize_undo(asked).is_some());
    assert_eq!(
        after.step(Pick::UndoResolution, asked, TrialOffer::None),
        None
    );
    assert!(after.snapshot.is_none() && after.host_trial().is_none());
}

#[test]
fn a_host_with_the_doctor_decides_the_bitrate_step_down() {
    let host = DoctorV2 {
        snapshot: Some(snapshot(true, Vec::new())),
        ..DoctorV2::default()
    };
    let can = host.abilities(TrialOffer::None, false, false, 40_000, true);
    assert!(can.bitrate && can.resize);
    assert_eq!(
        can.live_kbps, 45_000,
        "the encoder's live bitrate, as the host reports it"
    );
    // Never while this device's automatic bitrate owns it, or another request runs.
    assert!(
        !host
            .abilities(TrialOffer::Try, true, false, 40_000, true)
            .bitrate
    );
    assert!(
        !host
            .abilities(TrialOffer::Try, false, true, 40_000, true)
            .bitrate
    );
    // Nor on top of the classic trial while it is in force: its Undo comes first.
    assert!(
        !host
            .abilities(TrialOffer::Undo, false, false, 40_000, true)
            .bitrate
    );
    // The host's trial runs: no second one, from the host or the classic trial.
    let trying = DoctorV2 {
        snapshot: Some(snapshot(false, vec![trial(true)])),
        ..DoctorV2::default()
    };
    assert!(
        !trying
            .abilities(TrialOffer::Try, false, false, 40_000, true)
            .bitrate
    );
    // Without the host's doctor the classic trial's offer decides.
    let classic = DoctorV2::default();
    let can = classic.abilities(TrialOffer::Try, false, false, 40_000, false);
    assert!(can.bitrate && !can.resize);
    assert_eq!(can.live_kbps, 40_000);
    assert!(
        !classic
            .abilities(TrialOffer::None, false, false, 40_000, true)
            .bitrate
    );
    // While a step is on its way, nothing else is offered.
    let applying = DoctorV2 {
        applying: true,
        ..DoctorV2::default()
    };
    let can = applying.abilities(TrialOffer::Try, false, false, 40_000, true);
    assert!(!can.bitrate && !can.resize);
}

#[test]
fn a_refusal_shows_the_pcs_own_words() {
    let refused = HttpError::Api {
        status: 422,
        error: Box::new(ApiError::new(
            ErrorCode::NotWritable,
            "The bitrate changed since the trial, so it was kept.",
        )),
    };
    assert_eq!(
        plain(&refused),
        "The bitrate changed since the trial, so it was kept."
    );
}

#[test]
fn metalfx_is_judged_only_on_macos() {
    use config::Upscaling;
    assert_eq!(
        active_upscaler(Upscaling::MetalFx, true),
        ActiveUpscaler::MetalFx
    );
    assert_eq!(
        active_upscaler(Upscaling::MetalFx, false),
        ActiveUpscaler::Off
    );
    assert_eq!(
        active_upscaler(Upscaling::Bilinear, true),
        ActiveUpscaler::Off
    );
    assert_eq!(
        active_upscaler(Upscaling::Ai, false),
        ActiveUpscaler::Vendor
    );
    assert_eq!(
        active_upscaler(Upscaling::Sgsr1, false),
        ActiveUpscaler::Sgsr1
    );
    assert_eq!(platform() == Platform::MacOs, cfg!(target_os = "macos"));
}

#[test]
fn doctor_vrr_active_requires_effective_plan_vrr_without_fallback() {
    use config::WindowMode;
    assert!(doctor_vrr_active(
        true,
        false,
        WindowMode::Fullscreen,
        false,
        false
    ));
    assert!(doctor_vrr_active(
        true,
        false,
        WindowMode::Windowed,
        true,
        false
    ));
    assert!(doctor_vrr_active(
        true,
        false,
        WindowMode::Windowed,
        false,
        true
    ));
    assert!(!doctor_vrr_active(
        true,
        false,
        WindowMode::Windowed,
        false,
        false
    ));
    assert!(
        !doctor_vrr_active(false, false, WindowMode::Fullscreen, true, false),
        "fixed-refresh display with plan.vrr=false must not report VRR active in Stream Doctor"
    );
    assert!(
        !doctor_vrr_active(true, true, WindowMode::Fullscreen, true, false),
        "runtime VRR fallback must clear Stream Doctor VRR warnings"
    );
}

const PLAYS: Uses = Uses {
    picture: true,
    sound: true,
    input: true,
    controller: false,
};

#[test]
fn the_pcs_problems_show_until_it_reports_them_gone_and_never_from_an_old_answer() {
    let mut doctor = DoctorV2::default();
    let start = Instant::now();
    assert_eq!(
        doctor.problems(PLAYS, start),
        Page::default(),
        "nothing heard"
    );
    let broken = DoctorSnapshot {
        problems: vec![HostProblem::SoundStopped, HostProblem::ControllerDriver],
        ..snapshot(true, Vec::new())
    };
    doctor.hear(broken.clone(), start);
    assert_eq!(
        doctor.problems(PLAYS, start + PROBLEMS_EVERY).problems,
        [HostProblem::SoundStopped],
        "no controller here: its driver is not this player's problem"
    );
    // The page closed, or the reads fail: what was wrong then may be fixed.
    let late = start + Duration::from_millis(stream_problems::FRESH_MS);
    assert_eq!(doctor.problems(PLAYS, late), Page::default());
    doctor.hear(broken, late);
    assert!(!doctor.problems(PLAYS, late).problems.is_empty());
    doctor.hear(snapshot(true, Vec::new()), late + PROBLEMS_EVERY);
    assert_eq!(
        doctor.problems(PLAYS, late + PROBLEMS_EVERY),
        Page::default(),
        "gone with the first answer without it"
    );
}

/// The PC's answer while `problem` stands, with `remedy` on offer or in force.
fn colours(problem: HostProblem, remedy: RemedyId, trying: bool) -> DoctorSnapshot {
    DoctorSnapshot {
        active_trials: if trying {
            vec![ActiveTrial {
                trial_id: "t-9".into(),
                remedy,
                applied_value: 1,
                previous_value: 0,
                can_undo: true,
            }]
        } else {
            Vec::new()
        },
        eligible_remedies: if trying {
            Vec::new()
        } else {
            vec![EligibleRemedy {
                id: remedy,
                configurable: true,
                target_kbps: None,
                display: (remedy == RemedyId::HdrDisplay).then(|| "Living room TV".into()),
                reason: None,
                message: None,
            }]
        },
        problems: vec![problem],
        ..snapshot(false, Vec::new())
    }
}

#[test]
fn a_colour_remedy_is_applied_and_undone_from_the_pcs_own_answers() {
    let uses = Uses {
        controller: true,
        ..PLAYS
    };
    for (problem, remedy) in [
        (HostProblem::HdrPictureUnlabelled, RemedyId::Hdr10Picture),
        (HostProblem::HdrNeedsRealDisplay, RemedyId::HdrDisplay),
        (HostProblem::XboxControllerUnseen, RemedyId::XinputPad),
    ] {
        let now = Instant::now();
        let mut doctor = DoctorV2::default();
        doctor.hear(colours(problem, remedy, false), now);
        let page = doctor.problems(uses, now);
        assert!(!page.reconnect, "a new stream shows the same colours");
        let apply = page.colour[0].press().expect("a button at the text");
        assert_eq!(
            apply,
            Press {
                remedy,
                undo: false
            }
        );
        assert_eq!(
            doctor.step(Pick::Colour(apply), MODE, TrialOffer::None),
            Some(Step::HostApply(remedy))
        );
        // The answer to the step says so at once, without another read.
        doctor.hear(colours(problem, remedy, true), now);
        let undo = doctor.problems(uses, now).colour[0]
            .press()
            .expect("its undo");
        assert_eq!(undo, Press { remedy, undo: true });
        assert_eq!(
            doctor.step(Pick::Colour(undo), MODE, TrialOffer::None),
            Some(Step::HostUndo(remedy, "t-9".into()))
        );
        assert_eq!(
            doctor.step(Pick::Colour(apply), MODE, TrialOffer::None),
            None,
            "not offered twice"
        );
        doctor.hear(colours(problem, remedy, false), now);
        assert_eq!(
            doctor.step(Pick::Colour(undo), MODE, TrialOffer::None),
            None,
            "undone: the trial is gone"
        );
    }
}

#[test]
fn a_guest_or_a_pc_without_the_remedy_gets_no_step() {
    let press = Press {
        remedy: RemedyId::Hdr10Picture,
        undo: false,
    };
    let offered = colours(
        HostProblem::HdrPictureUnlabelled,
        RemedyId::Hdr10Picture,
        false,
    );
    let guest = DoctorSnapshot {
        caller_is_owner: false,
        ..offered.clone()
    };
    let without = DoctorSnapshot {
        eligible_remedies: Vec::new(),
        ..offered
    };
    let now = Instant::now();
    for answer in [guest, without] {
        let mut doctor = DoctorV2::default();
        doctor.hear(answer, now);
        assert_eq!(
            doctor.problems(PLAYS, now).colour,
            [Colour::Plain(HostProblem::HdrPictureUnlabelled)]
        );
        assert_eq!(
            doctor.step(Pick::Colour(press), MODE, TrialOffer::None),
            None
        );
    }
    let silent = DoctorV2::default();
    assert_eq!(
        silent.step(Pick::Colour(press), MODE, TrialOffer::None),
        None
    );
}

#[test]
fn a_read_from_before_a_remedy_does_not_replace_its_answer() {
    let mut poll = Poll::default();
    let start = Instant::now();
    assert!(poll.read(true, start, || {}));
    poll.overtaken();
    assert!(!poll.answered(), "read before the remedy went through");
    assert!(poll.read(true, start + POLL_EVERY, || {}));
    assert!(poll.answered(), "the next one counts");
    poll.overtaken();
    assert!(poll.read(true, start + 2 * POLL_EVERY, || {}));
    assert!(poll.answered(), "nothing was on its way");
}

#[test]
fn the_first_page_reads_the_pc_less_often_than_the_card() {
    let mut poll = Poll::default();
    let start = Instant::now();
    assert!(poll.read_every(PROBLEMS_EVERY, true, start, || {}));
    poll.answered();
    assert!(!poll.read_every(PROBLEMS_EVERY, true, start + POLL_EVERY, || {}));
    assert!(
        poll.read(true, start + POLL_EVERY, || {}),
        "the opened card does not wait for the page's pace"
    );
    poll.answered();
    let next = start + POLL_EVERY + PROBLEMS_EVERY;
    assert!(poll.read_every(PROBLEMS_EVERY, true, next, || {}));
}

#[test]
fn no_sound_names_the_reason_that_lies_on_this_device() {
    use crate::strings::{Lang, with_lang};
    with_lang(Lang::En, || {
        assert_eq!(sound_problem(false, false, 1.0), None);
        assert_eq!(sound_problem(false, false, 0.05), None);
        let off = sound_problem(false, true, 1.0).unwrap();
        assert!(off.contains("under Audio"), "{off}");
        assert_eq!(sound_problem(false, false, 0.0), Some(off));
        assert_eq!(
            sound_problem(true, true, 0.0),
            Some(pipeline::NO_OUTPUT),
            "turning the sound on again helps nothing without an output"
        );
    });
}

/// Controllers turned off can join the running stream; a monitor that only looks takes none.
#[test]
fn controllers_that_are_off_can_be_offered_where_the_stream_takes_them() {
    use crate::app_types::ControllersFrom;
    let off = config::Settings {
        controllers: false,
        ..Default::default()
    };
    let offered = |settings: &config::Settings, from: ControllersFrom, role, connected| {
        controllers_off(settings, &from, role, connected).is_some()
    };
    for role in [AppRole::Stream, AppRole::InputOnly] {
        assert!(offered(&off, ControllersFrom::Pc, role, 1));
    }
    assert!(!offered(
        &off,
        ControllersFrom::Settings,
        AppRole::RemoteMonitor,
        1
    ));
    assert!(!offered(&off, ControllersFrom::Pc, AppRole::Stream, 0));
    assert!(!offered(
        &off,
        ControllersFrom::StreamKind,
        AppRole::Stream,
        1
    ));
    let on = config::Settings::default();
    assert!(!offered(&on, ControllersFrom::Pc, AppRole::Stream, 1));
}
