//! Desktop wrapper around the shared wake-relay worker (`nightjar_core::wake_relay::worker`):
//! keeps Desktop's translated status text and [`WakeRelayView`].

use std::path::PathBuf;

use nightjar_core::http::ClientIdentity;
use nightjar_core::wake_relay::driver::Status;
use nightjar_core::wake_relay::worker::{
    LeaveFailure, LeaveHostFailure, Problem, WakeRelayController as SharedController, WorkerStatus,
};
use nightjar_desktop_config::hosts_types::Waker;
use nightjar_desktop_config::strings::{tr, trf};
use nightjar_desktop_ui::ui::WakeRelayView;
use std::sync::Arc;

fn wake_summary(status: Status) -> &'static str {
    match status {
        Status::PacketSent => tr("magic packets sent"),
        Status::WaitingForBoot => tr("waiting for the PC"),
        Status::HostAwake => tr("awake"),
        Status::TimedOut => tr("no answer in time"),
        Status::RateLimited => tr("rate limited"),
        Status::RejectedAuth => tr("rejected authorization"),
        Status::RejectedReplay => tr("rejected clock or replay"),
        Status::TargetNotOnLan => tr("not on this network"),
    }
}

fn format_problem(problem: &Problem) -> String {
    match problem {
        Problem::NoLan => {
            tr("This computer has no active IPv4 network for magic packets.").to_owned()
        }
        Problem::Socket(e) => trf("Could not start wake relay socket: {}", &[e]),
        Problem::Text(e) => e.clone(),
    }
}

fn format_leave_failure(failure: &LeaveFailure) -> String {
    match failure {
        LeaveFailure::Busy => {
            tr("Another Nightjar wake relay is running. Stop nightjar wake-relay first.").to_owned()
        }
        LeaveFailure::Message(s) | LeaveFailure::Remove(s) => s.clone(),
        LeaveFailure::Hosts(items) => items
            .iter()
            .map(|item| match item {
                LeaveHostFailure::NotPaired { name } => trf(
                    "{}: not paired anymore; remove it in the PC’s console",
                    &[name],
                ),
                LeaveHostFailure::Failed { name, why } => format!("{name}: {why}"),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn view_from(status: &WorkerStatus) -> WakeRelayView {
    WakeRelayView {
        running: status.running,
        paused_for_stream: status.paused_for_stream,
        conflict: status.conflict,
        targets: status.targets,
        devices: status.devices,
        refused: status.refused,
        last_wake: status
            .last_wake
            .as_ref()
            .map(|(pc, _, status)| format!("{pc}: {}", wake_summary(*status))),
        symmetric_nat: status.symmetric_nat,
        error: status.problem.as_ref().map(format_problem),
        has_saved: status.has_saved,
        busy: status.busy,
    }
}

/// Manages the background GUI wake relay thread when `settings.wake_relay` is on.
pub struct WakeRelayController {
    inner: SharedController,
}

impl WakeRelayController {
    pub fn new(store_dir: PathBuf, read_only: bool, waker: Waker) -> Self {
        Self {
            inner: SharedController::with_device_name(
                store_dir,
                read_only,
                waker,
                crate::hosts::device_name(),
                crate::second_screen::this_process(),
            ),
        }
    }

    pub fn sync(&mut self, enabled: bool, streaming: bool, identity: Option<Arc<ClientIdentity>>) {
        self.inner.sync(enabled, streaming, identity);
    }

    pub fn reenroll(&mut self) {
        self.inner.reenroll();
    }

    pub fn request_leave(&mut self, identity: Option<Arc<ClientIdentity>>) {
        self.inner.request_leave(identity);
    }

    pub fn take_leave_finished(&mut self) -> Option<Result<(), String>> {
        self.inner
            .take_leave_finished()
            .map(|result| result.map_err(|failure| format_leave_failure(&failure)))
    }

    pub fn status(&self) -> WakeRelayView {
        view_from(&self.inner.status())
    }

    pub fn stop_and_join(&mut self) {
        self.inner.stop_and_join();
    }
}

#[cfg(test)]
mod tests;
