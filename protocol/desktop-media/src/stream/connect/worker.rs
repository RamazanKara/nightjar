//! Worker thread lifecycle, cancellation deadlines, and teardown waiting for
//! desktop stream connection attempts.

use super::*;

/// Why a launch ended without a stream.
pub enum ConnectFailed {
    /// What to tell the user.
    Message(String),
    /// The PC no longer lists the selected game. Repeating that launch cannot help.
    AppMissing(String),
    /// The PC asks the user to confirm closing the running app; the plan launches again with
    /// the answer.
    ConfirmReplace {
        plan: Box<LaunchPlan>,
        /// The game that would close, when another device plays it.
        played: Option<nightjar_core::http::PlayingOn>,
    },
    /// A recovery found that the stream moved to `device`; it stops there.
    Moved { host: u64, app: i32, device: String },
    /// The PC refused full chroma after the launch: the plan that asked for it, whose app now runs
    /// on the PC, starts once more without it.
    PackedRefused(Box<LaunchPlan>),
}

/// A launch and session start running on a worker thread.
pub struct Connecting {
    pub shared: Arc<Shared>,
    pub interrupt: Interrupt,
    pub stage: String,
    pub app_name: String,
    pub host_name: String,
    pub host_id: u64,
    pub pacing: PacingMode,
    pub settings: Settings,
    pub(in crate::stream) plan: LaunchPlan,
    pub(in crate::stream) result: Receiver<Result<(Session, Facts, LaunchPlan), ConnectError>>,
    /// The worker's last sign of progress: [`CONNECT_TIMEOUT`] counts from here.
    pub(in crate::stream) progress: Instant,
    /// The worker, joined when the app leaves (`end_all_before`); None if it could not be started.
    pub(in crate::stream) worker: Option<std::thread::JoinHandle<()>>,
    /// Owned iOS/tvOS `AVAudioSession` hold, transferred into `Streaming` on success and released
    /// automatically on cancel, failure, timeout, or late-result reap without clobbering newer
    /// attempts.
    pub(in crate::stream) audio_session: Option<crate::ios_bridge::AudioSessionGuard>,
}

/// How long leaving waits for a launch in progress to end after cancelling it.
pub const LEAVE_WAIT: Duration = Duration::from_secs(5);

/// How long a launch may go without a sign of progress before the app ends it.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(300);

/// Whether a launch last showed progress at `progress` has waited [`CONNECT_TIMEOUT`] at `now`.
pub fn connect_overdue(progress: Instant, now: Instant) -> bool {
    now.saturating_duration_since(progress) >= CONNECT_TIMEOUT
}

/// Leaving: cancels all launches in progress and tears down once all finish within `wait`.
pub fn end_all_before(attempts: Vec<Connecting>, wait: Duration, teardown: impl FnOnce()) -> bool {
    let deadline = Instant::now() + wait;
    for connecting in &attempts {
        connecting.cancel();
    }
    let mut stopped = true;
    for connecting in attempts {
        let left = deadline.saturating_duration_since(Instant::now());
        if !connecting.finish(left) {
            stopped = false;
        }
    }
    if !stopped {
        eprintln!(
            "nightjar: a connection attempt did not end within {} ms of leaving; the window and its GPU device stay until the process exits, as it may still be using them",
            wait.as_millis()
        );
        return false;
    }
    teardown();
    true
}

/// Leaving with one launch in progress: [`end_all_before`].
#[cfg(test)]
pub fn end_before(connecting: Option<Connecting>, wait: Duration, teardown: impl FnOnce()) -> bool {
    end_all_before(connecting.into_iter().collect(), wait, teardown)
}

/// Waits for sessions still stopping before this attempt's first request. `Err` refuses
/// the launch: the previous session was still stopping at the deadline, and a new session
/// must never overlap it on the renderer's device (the Teardown contract). The unfinished
/// handles go back to `shared.teardowns` for the app either way; an interrupted wait is
/// `Ok`, leaving the cancelled attempt to the usual error path. A session that refuses a second
/// launch hangs (nightjar#414): waiting helps no more, and the refusal says to restart Nightjar.
pub(in crate::stream) fn wait_for_previous(
    previous: Vec<crate::stream::Teardown>,
    shared: &Shared,
    interrupt: &Interrupt,
) -> Result<(), String> {
    wait_for_previous_until(
        previous,
        shared,
        interrupt,
        Instant::now() + crate::stream::LEAVE_WAIT,
    )
}

pub(in crate::stream) fn wait_for_previous_until(
    previous: Vec<crate::stream::Teardown>,
    shared: &Shared,
    interrupt: &Interrupt,
    deadline: Instant,
) -> Result<(), String> {
    let began = Instant::now();
    let (mut refused, mut may_still_end) = (false, true);
    for mut ended in previous {
        if ended.is_abandoned() {
            if !interrupt.is_interrupted() {
                eprintln!(
                    "nightjar: a previous session abandoned a wedged video or sound thread; refusing to start while it holds the device"
                );
                may_still_end &= ended.refuse_start();
                refused = true;
            }
            lock(&shared.teardowns).push(ended);
            continue;
        }
        let mut stopped = ended.join_until(Instant::now());
        while !stopped && !interrupt.is_interrupted() && Instant::now() < deadline {
            stopped = ended.join_until((Instant::now() + Duration::from_millis(20)).min(deadline));
        }
        if !stopped {
            if !interrupt.is_interrupted() {
                eprintln!(
                    "nightjar: the previous session was still stopping after {} ms; refusing to start while it ends",
                    began.elapsed().as_millis()
                );
                may_still_end &= ended.refuse_start();
                refused = true;
            }
            lock(&shared.teardowns).push(ended);
        }
    }
    if !refused {
        return Ok(());
    }
    Err(tr(if may_still_end {
        MSG_PREVIOUS_STILL_ENDING
    } else {
        MSG_PREVIOUS_NEVER_ENDS
    })
    .to_owned())
}

impl Connecting {
    /// What this start was asked to do: a failed start's card makes it again.
    pub fn plan(&self) -> &LaunchPlan {
        &self.plan
    }

    /// The local pipeline was built after the PC accepted the launch. A video stage
    /// number alone is ambiguous, and device loss has its own recovery path.
    pub fn failed_video_rejoin(&self, away: bool) -> Option<LaunchPlan> {
        if self.interrupt.is_interrupted() || self.plan.join {
            return None;
        }
        let notices = lock(&self.shared.notices);
        if !notices
            .iter()
            .any(|notice| matches!(notice, Notice::DecoderFailed(_)))
            || notices
                .iter()
                .any(|notice| matches!(notice, Notice::RenderDeviceLost(_)))
        {
            return None;
        }
        drop(notices);
        automatic_rejoin(
            &self.plan,
            self.plan.role(),
            self.settings.auto_reconnect,
            away,
            0,
            false,
            false,
        )
    }

    /// Sessions this attempt set aside to stop.
    pub fn take_teardowns(&self) -> Vec<crate::stream::Teardown> {
        std::mem::take(&mut *lock(&self.shared.teardowns))
    }

    /// Shared device-loss latch for this attempt's decoder/session threads, watched by `Recovery`
    /// across start and asynchronous teardown.
    pub fn loss_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.shared.render_device_lost.clone()
    }

    /// The game this stream plays, for the recent list.
    pub fn recent_game(&self) -> Option<config::Recent> {
        recent_game(&self.plan)
    }

    pub fn start(
        mut plan: LaunchPlan,
        waker: Waker,
        previous: Vec<crate::stream::Teardown>,
    ) -> Self {
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        let mut audio_session = {
            let with_mic = ios_start_uses_mic(
                &plan.app,
                plan.small_stream_input_only,
                plan.settings.microphone,
                plan.mic_only(),
                plan.microphone_muted,
            );
            let guard = crate::ios_bridge::AudioSessionGuard::acquire(
                with_mic,
                plan.settings.mic_allow_bluetooth,
            );
            if with_mic {
                crate::ios_bridge::request_mic_permission();
            }
            Some(guard)
        };
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        let mut audio_session: Option<crate::ios_bridge::AudioSessionGuard> = None;
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        unsafe {
            if SDL_WasInit(SDL_INIT_AUDIO).0 == 0 && !SDL_InitSubSystem(SDL_INIT_AUDIO) {
                eprintln!(
                    "nightjar: stream audio could not start: {}",
                    crate::sdl::error()
                );
            }
        }
        if let Some(recovery) = &mut plan.recovery {
            recovery.begin(recovery::now_ms());
        }
        let limit = if plan.pacing == PacingMode::HostTimes {
            8
        } else {
            2
        };
        let shared = Shared::new(waker.clone(), limit);
        shared.host_times.store(
            plan.pacing == PacingMode::HostTimes,
            std::sync::atomic::Ordering::Relaxed,
        );
        let interrupt = Interrupt::default();
        let (sender, result) = channel();
        let app_name = plan.app.name.clone();
        let host_name = plan.host_name.clone();
        let (host_id, pacing, settings) = (plan.host_id, plan.pacing, plan.settings.clone());
        let worker_shared = shared.clone();
        let worker_interrupt = interrupt.clone();
        let worker_plan = plan.clone();
        let stopping = Arc::new(std::sync::Mutex::new(previous));
        let worker_stopping = stopping.clone();
        let worker = std::thread::Builder::new()
            .name("connect".into())
            .spawn(move || {
                let previous = std::mem::take(&mut *lock(&worker_stopping));
                drop(worker_stopping);
                // Scope `worker_plan` (and any `DeviceRef` / `Arc<Shared>`) so they are dropped
                // strictly before `sender.send(result)` can unblock teardown on the UI thread.
                let result: Result<(Session, Facts, LaunchPlan), ConnectError> = {
                    let mut worker_plan = worker_plan;
                    match wait_for_previous(previous, &worker_shared, &worker_interrupt) {
                        Err(message) => Err(message.into()),
                        Ok(()) => {
                            let teardown_shared = worker_shared.clone();
                            match connect_with_recovery(
                                &mut worker_plan,
                                worker_shared,
                                &worker_interrupt,
                            ) {
                                Ok((session, _)) if worker_interrupt.is_interrupted() => {
                                    if !session.stop_checked() {
                                        lock(&teardown_shared.teardowns)
                                            .push(crate::stream::Teardown::abandoned());
                                    }
                                    Err("Cancelled.".into())
                                }
                                Ok((session, facts)) => Ok((session, facts, worker_plan)),
                                Err(e) => Err(e),
                            }
                        }
                    }
                };
                if let Err(err) = sender.send(result)
                    && let Ok((session, _, _)) = err.0
                {
                    session.stop();
                }
                waker();
            })
            .inspect_err(|e| eprintln!("nightjar: the connect thread cannot start: {e}"))
            .ok();
        if worker.is_none() {
            audio_session = None;
            lock(&shared.teardowns).append(&mut lock(&stopping));
        }
        Self {
            shared,
            interrupt,
            stage: initial_stage_text().into(),
            app_name,
            host_name,
            host_id,
            pacing,
            settings,
            plan,
            result,
            progress: Instant::now(),
            worker,
            audio_session,
        }
    }

    /// Cancels the launch and waits up to `wait` for the worker to end, stopping a session it
    /// started.
    pub fn finish(self, wait: Duration) -> bool {
        self.cancel();
        let deadline = Instant::now() + wait;
        let mut teardown = crate::stream::Teardown::none();
        match self.result.recv_timeout(wait) {
            Ok(Ok((session, _, _))) => {
                lock(&self.shared.roam_watch).take();
                teardown = crate::stream::reap_session(session);
            }
            Ok(Err(_)) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return false,
        }
        let mut worker_ended = true;
        if let Some(worker) = self.worker {
            while !worker.is_finished() {
                if Instant::now() >= deadline {
                    worker_ended = false;
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if worker_ended && worker.join().is_err() {
                eprintln!("nightjar: the connect thread panicked");
            }
        }
        let mut teardown = teardown;
        let mut stopped = teardown.join_until(deadline);
        for mut ended in std::mem::take(&mut *lock(&self.shared.teardowns)) {
            stopped &= ended.join_until(deadline);
        }
        if !stopped {
            eprintln!(
                "nightjar: a session did not stop within {} ms of leaving; the renderer stays until the process exits",
                wait.as_millis()
            );
        }
        // `self.audio_session` drops here, deactivating `AVAudioSession` only if no newer attempt
        // or stream holds it.
        worker_ended && stopped
    }

    /// The stream presents for a VRR display.
    pub fn vrr(&self) -> bool {
        self.plan.vrr
    }

    /// Ok(Some) once streaming, Err on failure.
    pub fn poll(&mut self) -> Result<Option<(Session, Facts)>, ConnectFailed> {
        let expired = self
            .plan
            .recovery
            .as_ref()
            .is_some_and(|r| r.remaining(recovery::now_ms()) == 0);
        if expired {
            self.cancel();
        }
        let notices = std::mem::take(&mut *lock(&self.shared.notices));
        let mut keep = Vec::new();
        let mut decoder_failed = None;
        for notice in notices {
            match notice {
                Notice::Stage(stage) => {
                    self.stage = stage_text(stage).into();
                    self.progress = Instant::now();
                }
                Notice::StartWaits(wait) => {
                    self.stage = wait_text(wait).into();
                    self.progress = Instant::now();
                }
                Notice::Reconnecting(attempt) => {
                    keep.clear();
                    decoder_failed = None;
                    self.stage = reconnecting_stage_text(attempt);
                    self.progress = Instant::now();
                }
                Notice::WaitingFor(what) => {
                    self.stage = waiting_text(what).into();
                    self.progress = Instant::now();
                }
                notice @ (Notice::DecoderFailed(_) | Notice::RenderDeviceLost(_)) => {
                    if let Notice::DecoderFailed(text) | Notice::RenderDeviceLost(text) = &notice {
                        decoder_failed.get_or_insert_with(|| text.clone());
                    }
                    keep.push(notice);
                }
                other => keep.push(other),
            }
        }
        if !keep.is_empty() {
            let mut queue = lock(&self.shared.notices);
            keep.append(&mut queue);
            *queue = keep;
        }
        match self.result.try_recv() {
            Ok(Ok((session, facts, plan))) => {
                if expired {
                    lock(&self.shared.roam_watch).take();
                    lock(&self.shared.teardowns).push(crate::stream::reap_session(session));
                    self.audio_session = None;
                    Err(ConnectFailed::Message(recovery_gave_up(
                        lock(&self.shared.last_failure).as_deref(),
                    )))
                } else {
                    self.plan = plan;
                    Ok(Some((session, facts)))
                }
            }
            Ok(Err(e)) => {
                self.audio_session = None;
                Err(if let Some(device) = e.moved_to {
                    ConnectFailed::Moved {
                        host: self.host_id,
                        app: self.plan.app.id,
                        device,
                    }
                } else if e.refusal == Some(LaunchFailureKind::AppMissing) {
                    ConnectFailed::AppMissing(e.message)
                } else if expired {
                    ConnectFailed::Message(recovery_gave_up(lock(&self.shared.last_failure).as_deref()))
                } else if e.asks_replace && self.plan.pause_and_play.is_none() {
                    let mut plan = Box::new(self.plan.clone());
                    plan.pause_and_play = lock(&self.shared.pause_offer).take();
                    ConnectFailed::ConfirmReplace {
                        plan,
                        played: lock(&self.shared.replaces).take(),
                    }
                } else if e.packed_refused {
                    // The app already started. The next request resumes it.
                    let mut plan = Box::new(self.plan.clone());
                    plan.pause_and_play = None;
                    ConnectFailed::PackedRefused(plan)
                } else {
                    ConnectFailed::Message(decoder_failed.unwrap_or(e.message))
                })
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.audio_session = None;
                Err(ConnectFailed::Message(
                    "The connection attempt ended.".into(),
                ))
            }
        }
    }

    pub fn cancel(&self) {
        self.interrupt.interrupt();
        if let Some(client) = &*lock(&self.shared.host_client) {
            client.cancel_pending_requests();
        }
    }
}

#[derive(Default)]
pub(in crate::stream) struct ConnectError {
    pub(in crate::stream) message: String,
    pub(in crate::stream) refusal: Option<LaunchFailureKind>,
    pub(in crate::stream) retryable: bool,
    pub(in crate::stream) asks_replace: bool,
    pub(in crate::stream) moved_to: Option<String>,
    pub(in crate::stream) packed_refused: bool,
    pub(in crate::stream) cause: Option<&'static str>,
}

impl ConnectError {
    pub(super) fn host_refused(code: i32, message: &str, guarded: bool) -> Self {
        let (kind, message) = nightjar_desktop_config::failure_text::launch_refusal(code, message);
        if guarded && kind != LaunchFailureKind::AppMissing {
            return pause_unavailable_text().into();
        }
        Self {
            message,
            refusal: Some(kind),
            ..Self::default()
        }
    }
}

impl From<String> for ConnectError {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

impl From<&str> for ConnectError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// Whether iOS `Connect::start` should configure `AVAudioSession` for recording and prompt for
/// microphone permission up front (deferred until unmute when starting muted).
#[cfg_attr(not(any(target_os = "ios", target_os = "tvos")), allow(dead_code))]
fn ios_start_uses_mic(
    app: &nightjar_policy::http::App,
    small_stream_input_only: bool,
    settings_microphone: bool,
    mic_only: bool,
    microphone_muted: bool,
) -> bool {
    let role = if mic_only {
        AppRole::InputOnly
    } else {
        app.role(small_stream_input_only)
    };
    !microphone_muted && role != AppRole::RemoteMonitor && (settings_microphone || mic_only)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::http::{App, AppControl};

    fn test_app(control: AppControl) -> App {
        App {
            name: "Game".into(),
            id: 1,
            hdr_supported: false,
            uuid: String::new(),
            host_index: None,
            art_version: String::new(),
            desktop: false,
            control,
            monitor_resume: false,
        }
    }

    #[test]
    fn ios_start_uses_mic_respects_mute_and_role() {
        let game = test_app(AppControl::None);
        let monitor = test_app(AppControl::Monitor);
        assert!(ios_start_uses_mic(&game, false, true, false, false));
        assert!(
            !ios_start_uses_mic(&game, false, true, false, true),
            "muted start defers PlayAndRecord and permission prompt"
        );
        assert!(!ios_start_uses_mic(&game, false, false, false, false));
        assert!(ios_start_uses_mic(&game, false, false, true, false));
        assert!(!ios_start_uses_mic(&game, false, false, true, true));
        assert!(!ios_start_uses_mic(&monitor, false, true, false, false));
    }

    /// A previous session still stopping at the deadline refuses the launch instead of
    /// overlapping it, and its teardown handle is handed back to the app.
    #[test]
    fn a_previous_session_still_stopping_refuses_the_launch() {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let stuck = crate::stream::spawn_background(move || {
            let _ = released.recv();
        });
        let shared = Shared::new(std::sync::Arc::new(|| {}), 2);
        let refused = wait_for_previous_until(
            vec![stuck],
            &shared,
            &Interrupt::default(),
            Instant::now() + Duration::from_millis(50),
        );
        let message = refused.expect_err("the launch is refused while the previous ends");
        assert!(message.contains("still ending"), "{message}");
        let kept = std::mem::take(&mut *lock(&shared.teardowns));
        assert_eq!(
            kept.len(),
            1,
            "the session still stopping is handed to the app"
        );
        let refused_again = wait_for_previous_until(
            kept,
            &shared,
            &Interrupt::default(),
            Instant::now() + Duration::from_millis(50),
        );
        let message = refused_again.expect_err("the launch is refused again");
        assert!(message.contains("Close Nightjar"), "{message}");
        let mut kept = std::mem::take(&mut *lock(&shared.teardowns));
        release.send(()).expect("release the teardown");
        assert!(kept[0].join_until(Instant::now() + Duration::from_secs(10)));
    }

    #[test]
    fn a_previous_session_that_ended_lets_the_launch_proceed() {
        let ended = crate::stream::spawn_background(|| {});
        let shared = Shared::new(std::sync::Arc::new(|| {}), 2);
        let proceeded = wait_for_previous_until(
            vec![ended],
            &shared,
            &Interrupt::default(),
            Instant::now() + Duration::from_secs(10),
        );
        assert!(proceeded.is_ok());
        assert!(lock(&shared.teardowns).is_empty());
    }
}
