//! A start's decoder checks on a worker thread.
//!
//! The 4:4:4/10-bit check, the plain HEVC and AV1 check and the packed full-chroma check each
//! open a decoder and decode fixtures. A driver reset inside such a call cannot be interrupted:
//! run from `App::launch_ready`, they held the frame that draws the window and answers Cancel and
//! the deadline (nightjar#115's symptom class). Their decodes run here instead. The packed check's
//! draw and readback stay on the renderer's thread (`packed444::draw_decoded`), whose render
//! targets they are; only its decodes moved.
//!
//! The worker holds a `DeviceRef` on the renderer's device for its whole run, so a renderer made
//! again after a driver reset does not free the device under it. A check that does not answer is
//! abandoned after [`PROBE_TIMEOUT`]: its worker ends on its own (a thread inside a driver call
//! cannot be stopped), its device stays held until then, and the start ends with a message that
//! names the graphics driver.

use super::*;

/// How long a start's decoder checks may run before the start ends. The checks decode a few small
/// fixtures (well under a second while the graphics driver answers), so only a decoder or device
/// call that cannot answer, as after a driver reset, reaches it.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long opt-in BenQ GR10 dock VRR recovery may run before timing out (covers 600 ms settle +
/// up to 30 s USB re-enumeration and display/Ethernet return).
pub const DOCK_RECOVERY_TIMEOUT: Duration = Duration::from_secs(38);

/// Whether decoder checks started at `started` have waited `timeout` at `now`.
pub fn probe_overdue_after(started: Instant, now: Instant, timeout: Duration) -> bool {
    now.saturating_duration_since(started) >= timeout
}

/// Whether decoder checks started at `started` have waited [`PROBE_TIMEOUT`] at `now`.
#[cfg(test)]
pub fn probe_overdue(started: Instant, now: Instant) -> bool {
    probe_overdue_after(started, now, PROBE_TIMEOUT)
}

/// What a worker checks.
pub(crate) enum ProbeWork {
    /// The 4:4:4/10-bit formats and/or the plain HEVC and AV1 ones, each with the key its result
    /// is kept under and the formats to check. `device`: the renderer's device (Direct3D 11 on
    /// Windows, the SDL GPU device elsewhere) for the plane shader check.
    ColorAndBase {
        color: Option<(ProbeKey, u32)>,
        base: Option<(ProbeKey, u32)>,
        device: *mut std::ffi::c_void,
    },
    /// The packed full-chroma fixtures, decoded for `hardware`; the launcher draws them.
    Packed { hardware: Hardware },
    /// Opt-in SteamOS BenQ GR10 pre-stream dock VRR recovery, cancellable via `cancel`.
    DockVrrRecovery {
        enabled: bool,
        vrr_active: bool,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    },
}

/// What a worker found.
pub(crate) enum ProbeResult {
    ColorAndBase {
        color: Option<(ProbeKey, (u32, String))>,
        base: Option<(ProbeKey, stream::color_probe::Base)>,
    },
    Packed(Result<stream::packed444::Decodes, String>),
    DockVrrRecovery(stream::steamos_vrr::gr10_recovery::Outcome),
}

// The renderer's device pointer is read on the main thread, and the device is held by a
// `DeviceRef` for the worker's whole run: Direct3D 11 devices are free-threaded, and SDL's GPU
// device is used off the presenting thread for shader creation by `pyrowave_mode::settings_probe`
// too. Nothing else of the renderer crosses.
unsafe impl Send for ProbeWork {}

impl ProbeWork {
    fn run(self) -> ProbeResult {
        match self {
            Self::ColorAndBase {
                color,
                base,
                device,
            } => {
                // One budget for both checks: a V4L2 M2M decoder that never answers costs a start
                // at most this much, however many fixtures the two checks decode (issue 77).
                let mut budget = stream::color_probe::ProbeBudget::default();
                let color = color.map(|(key, wanted)| {
                    let found = stream::color_probe::probe(
                        key.0,
                        wanted,
                        |ten_bit| stream::color_probe::planes_drawable_device(device, ten_bit),
                        &mut budget,
                    );
                    (key, found)
                });
                let base = base.map(|(key, wanted)| {
                    (
                        key,
                        stream::color_probe::probe_base(key.0, wanted, key.2, &mut budget),
                    )
                });
                ProbeResult::ColorAndBase { color, base }
            }
            Self::Packed { hardware } => {
                ProbeResult::Packed(stream::packed444::decode_all(hardware))
            }
            Self::DockVrrRecovery {
                enabled,
                vrr_active,
                cancel,
            } => ProbeResult::DockVrrRecovery(stream::steamos_vrr::gr10_recovery::run_live(
                enabled, vrr_active, &cancel,
            )),
        }
    }

    fn stage(&self) -> &'static str {
        match self {
            Self::DockVrrRecovery { .. } => strings::en("Checking dock VRR"),
            Self::ColorAndBase { .. } | Self::Packed { .. } => strings::en("Connecting"),
        }
    }

    fn timeout(&self) -> Duration {
        match self {
            Self::DockVrrRecovery { .. } => DOCK_RECOVERY_TIMEOUT,
            Self::ColorAndBase { .. } | Self::Packed { .. } => PROBE_TIMEOUT,
        }
    }

    fn cancel_handle(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        match self {
            Self::DockVrrRecovery { cancel, .. } => Some(cancel.clone()),
            Self::ColorAndBase { .. } | Self::Packed { .. } => None,
        }
    }
}

/// What the launcher does with a check this frame.
pub(crate) enum ProbeStep {
    Waiting,
    /// Nothing answered in [`PROBE_TIMEOUT`].
    Overdue,
    Done(ProbeResult),
    /// The worker ended without a result (it panicked).
    Failed,
}

/// An automatic check is allowed once per display. After a driver reset
/// only a deliberate Play can try the decoder again in this process.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LibraryProbe {
    Ready,
    Started,
    Disabled,
}

impl LibraryProbe {
    pub(crate) fn renderer_lost(&mut self) {
        *self = Self::Disabled;
    }

    pub(crate) fn forget_display(&mut self) {
        if *self == Self::Started {
            *self = Self::Ready;
        }
    }

    pub(crate) fn begin(&mut self) -> bool {
        if *self != Self::Ready {
            return false;
        }
        *self = Self::Started;
        true
    }
}

/// A start's decoder checks running on a worker thread.
pub(crate) struct LaunchProbe {
    /// Empty for a background library check until a launch needs the device.
    launch: Option<(u64, i32, bool, LaunchKind)>,
    app_name: String,
    /// The decoder the packed fixtures were decoded for (its result's cache key).
    hardware: Hardware,
    result: Receiver<ProbeResult>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// A hotplug while the worker was in the driver invalidates its eventual answer too.
    pub(crate) stale: bool,
    /// The renderer's device, held for the worker and until the launcher lets go of the check.
    #[cfg_attr(not(windows), allow(dead_code))]
    device: media::DeviceRef,
    started: Instant,
    stage: &'static str,
    timeout: Duration,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl LaunchProbe {
    /// Starts `work` on a worker with a reference on `device`, which must be the renderer's device
    /// just read on the main thread.
    pub(crate) fn start(
        work: ProbeWork,
        device: media::DeviceRef,
        launch: Option<(u64, i32, bool, LaunchKind)>,
        app_name: String,
        hardware: Hardware,
        wake: hosts::Waker,
    ) -> Self {
        let stage = work.stage();
        let timeout = work.timeout();
        let cancel = work.cancel_handle();
        let (sender, result) = channel();
        let worker_device = device.clone();
        // The channel must have an answer (or have disconnected, even after
        // a panic) before the launcher can consume this one wakeup.
        struct Wake(hosts::Waker);
        impl Drop for Wake {
            fn drop(&mut self) {
                (self.0)();
            }
        }
        let notify = Wake(wake);
        let worker = std::thread::Builder::new()
            .name("probe".into())
            .spawn(move || {
                let _notify = notify;
                let reply = sender;
                let _held = worker_device;
                let _ = reply.send(work.run());
            })
            .inspect_err(|e| eprintln!("nightjar: the decoder check thread cannot start: {e}"))
            .ok();
        Self {
            launch,
            app_name,
            hardware,
            result,
            worker,
            stale: false,
            device,
            started: Instant::now(),
            stage,
            timeout,
            cancel,
        }
    }

    /// How long the start has waited for the checks.
    pub(crate) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub(crate) fn is_dock_vrr(&self) -> bool {
        self.cancel.is_some()
    }

    pub(crate) fn stage(&self) -> &'static str {
        self.stage
    }

    pub(crate) fn cancel(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(crate) fn launch(&self) -> Option<(u64, i32, bool, LaunchKind)> {
        self.launch
    }

    pub(crate) fn claim(&mut self, launch: (u64, i32, bool, LaunchKind), name: String) {
        debug_assert!(self.launch.is_none());
        self.launch = Some(launch);
        self.app_name = name;
    }

    pub(crate) fn remaining(&self) -> Duration {
        self.timeout.saturating_sub(self.elapsed())
    }

    pub(crate) fn app_name(&self) -> &str {
        &self.app_name
    }

    pub(crate) fn hardware(&self) -> Hardware {
        self.hardware
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn device(&self) -> &media::DeviceRef {
        &self.device
    }

    /// The result first, so one that arrives just under [`PROBE_TIMEOUT`] is read and not reported
    /// as no answer.
    pub(crate) fn poll(&mut self) -> ProbeStep {
        match self.result.try_recv() {
            Ok(result) => ProbeStep::Done(result),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if probe_overdue_after(self.started, Instant::now(), self.timeout) {
                    ProbeStep::Overdue
                } else {
                    ProbeStep::Waiting
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ProbeStep::Failed,
        }
    }

    /// Whether the worker has ended (its result may still be waiting to be read).
    pub(crate) fn ended(&mut self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(|worker| worker.is_finished())
    }

    /// Waits for the worker until `deadline`: true once it ended. The result is not wanted: a
    /// check the launcher let go of does not draw anything.
    pub(crate) fn finish_until(mut self, deadline: Instant) -> bool {
        drop(self.result);
        let Some(worker) = self.worker.take() else {
            return true;
        };
        while !worker.is_finished() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if worker.join().is_err() {
            eprintln!("nightjar: the decoder check thread panicked");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_stops_being_waited_for_at_its_deadline() {
        let started = Instant::now();
        assert!(!probe_overdue(
            started,
            started + PROBE_TIMEOUT - Duration::from_millis(1)
        ));
        assert!(probe_overdue(started, started + PROBE_TIMEOUT));
    }

    #[test]
    fn a_check_that_answered_before_the_deadline_is_read() {
        let (sender, result) = channel();
        let worker = std::thread::spawn(move || {
            let _ = sender.send(ProbeResult::Packed(Ok(Vec::new())));
        });
        let mut probe = LaunchProbe {
            launch: Some((1, 9, false, LaunchKind::Stream)),
            stale: false,
            app_name: "Zelda".into(),
            hardware: Hardware::None,
            result,
            worker: Some(worker),
            device: media::DeviceRef::default(),
            started: Instant::now() - PROBE_TIMEOUT,
            stage: strings::en("Connecting"),
            timeout: PROBE_TIMEOUT,
            cancel: None,
        };
        while !probe.ended() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            matches!(probe.poll(), ProbeStep::Done(ProbeResult::Packed(Ok(decoded))) if decoded.is_empty()),
            "the answer is read although the deadline has passed"
        );
    }

    #[test]
    fn a_stuck_check_is_abandoned_at_the_deadline() {
        let (_release, held) = channel::<()>();
        let worker = std::thread::spawn(move || {
            let _ = held.recv();
        });
        let probe = LaunchProbe {
            launch: Some((1, 9, false, LaunchKind::Stream)),
            stale: false,
            app_name: "Zelda".into(),
            hardware: Hardware::None,
            result: channel().1,
            worker: Some(worker),
            device: media::DeviceRef::default(),
            started: Instant::now(),
            stage: strings::en("Connecting"),
            timeout: PROBE_TIMEOUT,
            cancel: None,
        };
        let started = Instant::now();
        assert!(
            !probe.finish_until(started + Duration::from_millis(50)),
            "the wait is bounded"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn losing_the_renderer_during_a_library_check_leaves_only_play_enabled() {
        let mut library = LibraryProbe::Ready;
        let mut starts = 0;
        let mut check = |launch| {
            starts += 1;
            LaunchProbe::start(
                ProbeWork::ColorAndBase {
                    color: None,
                    base: None,
                    device: std::ptr::null_mut(),
                },
                media::DeviceRef::default(),
                launch,
                String::new(),
                Hardware::None,
                Arc::new(|| {}),
            )
        };
        let lost = library.begin().then(|| check(None)).unwrap();
        assert!(lost.launch().is_none());
        library.renderer_lost();
        assert!(lost.finish_until(Instant::now() + Duration::from_secs(5)));
        for _ in 0..7 {
            library.forget_display();
            assert!(library.begin().then(|| check(None)).is_none());
        }
        let play = check(Some((1, 7, false, LaunchKind::Stream)));
        assert_eq!(play.launch().unwrap().1, 7);
        assert!(play.finish_until(Instant::now() + Duration::from_secs(5)));
        assert_eq!(starts, 2);
    }

    #[test]
    fn a_still_library_wakes_once_with_the_decoder_answer_already_readable() {
        let (wake, event) = channel();
        let mut probe = LaunchProbe::start(
            ProbeWork::ColorAndBase {
                color: None,
                base: None,
                device: std::ptr::null_mut(),
            },
            media::DeviceRef::default(),
            None,
            String::new(),
            Hardware::None,
            Arc::new(move || wake.send(()).unwrap()),
        );
        assert!(probe.launch().is_none());
        probe.claim((1, 7, false, LaunchKind::Stream), "Game".into());
        assert_eq!(probe.launch().unwrap().1, 7);
        event
            .recv_timeout(Duration::from_secs(5))
            .expect("no mouse or repaint");
        assert!(matches!(
            probe.poll(),
            ProbeStep::Done(ProbeResult::ColorAndBase { .. })
        ));
        assert!(probe.finish_until(Instant::now() + Duration::from_secs(5)));
        assert!(event.try_recv().is_err());
    }

    #[test]
    fn dock_vrr_probe_uses_its_own_stage_timeout_and_cancel_handle() {
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let work = ProbeWork::DockVrrRecovery {
            enabled: false,
            vrr_active: true,
            cancel: cancel.clone(),
        };
        assert_eq!(work.stage(), "Checking dock VRR");
        assert_eq!(work.timeout(), DOCK_RECOVERY_TIMEOUT);
        let mut probe = LaunchProbe::start(
            work,
            media::DeviceRef::default(),
            Some((1, 7, false, LaunchKind::Stream)),
            "Zelda".into(),
            Hardware::None,
            Arc::new(|| {}),
        );
        probe.cancel();
        assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
        while !probe.ended() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(
            probe.poll(),
            ProbeStep::Done(ProbeResult::DockVrrRecovery(
                stream::steamos_vrr::gr10_recovery::Outcome::Skipped(
                    stream::steamos_vrr::gr10_recovery::SkipReason::Disabled
                )
            ))
        ));
    }
}
