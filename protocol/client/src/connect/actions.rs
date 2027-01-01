//! Shared post-connect session actions: isolated cancellable hardware metrics
//! polling, throttled server commands, clipboard text/image, bitrate, quit,
//! native session actions, and stream-move queries.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use nightjar_policy::http::{AppRole, HostStatus};
use nightjar_policy::overlay::{HardwareAnswer, HardwarePoll};
use nightjar_policy::permissions::{
    StreamPermissionContext, can_quit_or_control_session,
};

use crate::http::{self, HostClient, Launched};

/// When to ask for the hardware metrics, driven by [`HardwarePoll`]. The caller makes the request.
///
/// Terminal host refusals (403, 404, 409, or unsupported schema version) permanently disable
/// polling for this session.
pub struct HardwareMetricsPoller {
    poll: Mutex<HardwarePoll>,
    permanently_unavailable: AtomicBool,
}

impl Default for HardwareMetricsPoller {
    fn default() -> Self {
        Self::new()
    }
}

impl HardwareMetricsPoller {
    pub fn new() -> Self {
        Self {
            poll: Mutex::new(HardwarePoll::default()),
            permanently_unavailable: AtomicBool::new(false),
        }
    }

    /// Ends the active poll generation; an answer still on its way no longer counts.
    pub fn stop(&self) {
        self.poll.lock().unwrap_or_else(|p| p.into_inner()).stop();
    }

    pub fn is_unavailable(&self) -> bool {
        self.permanently_unavailable.load(Ordering::Acquire)
            || self
                .poll
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .unavailable()
    }

    /// Checks whether a request is due at `now_ms`. Returns `Some(generation)` when due.
    pub fn due(&self, now_ms: u64, wanted: bool) -> Option<u32> {
        if self.permanently_unavailable.load(Ordering::Acquire) {
            return None;
        }
        self.poll
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .due(now_ms, wanted)
    }

    /// Records a host answer, `(sampled_at_unix_ms, interval_ms)` or a classified failure, for
    /// `generation`. Returns `(should_show, next_delay_ms, permanently_unavailable)`.
    pub fn finish_step_sample(
        &self,
        generation: u32,
        now_ms: u64,
        result: Result<(i64, u32), HardwareStepError>,
    ) -> (bool, u64, bool) {
        let mut poll = self.poll.lock().unwrap_or_else(|p| p.into_inner());
        let (answer, delay) = match result {
            Ok((sampled_at_unix_ms, interval_ms)) => (
                HardwareAnswer::Sample {
                    sampled_at_unix_ms,
                    interval_ms,
                },
                u64::from(interval_ms).max(HardwarePoll::MIN_INTERVAL_MS),
            ),
            Err(HardwareStepError::Unavailable) => {
                self.permanently_unavailable.store(true, Ordering::Release);
                (HardwareAnswer::Unavailable, HardwarePoll::RETRY_MS)
            }
            Err(HardwareStepError::Failed) => (HardwareAnswer::Failed, HardwarePoll::RETRY_MS),
        };
        let show = poll.answered(generation, now_ms, answer);
        let unavail = self.permanently_unavailable.load(Ordering::Acquire) || poll.unavailable();
        if unavail {
            self.permanently_unavailable.store(true, Ordering::Release);
        }
        (show, delay, unavail)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareStepError {
    Failed,
    Unavailable,
}

/// Checks whether an ended session is confirmed by a paired host's serverinfo.
pub fn serverinfo_confirms_ended_session(
    stop_requested: bool,
    role: AppRole,
    is_control_action: bool,
    info: &HostStatus,
) -> bool {
    if stop_requested || role != AppRole::Stream || is_control_action {
        return false;
    }
    info.paired
        && info.capabilities.has_permission(
            nightjar_policy::http::PERMISSION_VIEW | nightjar_policy::http::PERMISSION_LAUNCH,
        )
        && info.session_idle
        && info.current_game == 0
        && info.current_game_uuid.as_deref().is_none_or(str::is_empty)
}

/// Validate permission and quit only the game attached to this stream.
pub fn quit_app(
    client: &HostClient,
    ctx: &StreamPermissionContext,
    launch: &Launched,
) -> Result<(), http::Error> {
    if !can_quit_or_control_session(ctx) || (launch.targeted_quit && launch.game_target.is_none()) {
        return Err(http::Error::InvalidArgument(
            "The host denied permission to quit this app.".into(),
        ));
    }
    if !client.cancel_game(launch.game_target.as_ref())? {
        return Err(http::Error::Malformed(
            "The host did not quit the app.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_metrics_poller_cancels_stale_and_latches_403_404_409() {
        let poller = HardwareMetricsPoller::new();
        let gen1 = poller.due(1000, true).expect("first due");
        poller.stop();
        // Stale answer for gen1 must be ignored.
        let (show, _, unavail) = poller.finish_step_sample(gen1, 1100, Ok((500, 2000)));
        assert!(!show);
        assert!(!unavail);

        // New generation receives 404 -> permanently unavailable.
        let gen2 = poller.due(2000, true).expect("second due");
        let (show2, _, unavail2) =
            poller.finish_step_sample(gen2, 2100, Err(HardwareStepError::Unavailable));
        assert!(!show2);
        assert!(unavail2);
        assert!(poller.due(50_000, true).is_none());
    }
}
