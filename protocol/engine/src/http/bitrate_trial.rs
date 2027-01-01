//! One reversible reduction on a host that offers live encoder bitrate changes. Shared by
//! desktop and webOS, always on a worker. Undo first checks that the trial is still in effect.

use nightjar_policy::health::{BitrateTrial, TrialRefused};
use nightjar_policy::http::Feature;

impl<P> crate::http::Client<P> {
    pub fn bitrate_trial(&self, trial: BitrateTrial, undo: bool) -> TrialOutcome {
        let live = || {
            let info = self.server_info_https().map_err(|e| e.to_string())?;
            if !info.capabilities.has(Feature::RuntimeBitrate) {
                return Err("The PC does not allow bitrate changes.".to_owned());
            }
            Ok(info.encoder_bitrate_kbps)
        };
        run_trial(trial, undo, live, |kbps| {
            self.set_bitrate(kbps).map_err(|e| e.to_string())
        })
    }
}

#[derive(Debug, PartialEq)]
pub enum TrialError {
    Refused(TrialRefused),
    /// The host could not be asked; the text says why.
    Failed(String),
}

/// What the worker brings back from a trial step: the live encoder bitrate it started from (0
/// when unknown) and the bitrate the host applied.
#[derive(Debug, PartialEq)]
pub struct TrialOutcome {
    pub undo: bool,
    pub live_kbps: u32,
    pub result: Result<u32, TrialError>,
}

/// One trial step off the main thread: `live` reads the host's live encoder bitrate, `set` asks
/// for a bitrate and returns the one applied. `trial` is a copy. The UI applies the outcome
/// to the stream's own.
pub fn run_trial(
    mut trial: BitrateTrial,
    undo: bool,
    live: impl FnOnce() -> Result<u32, String>,
    set: impl FnOnce(u32) -> Result<u32, String>,
) -> TrialOutcome {
    let live_kbps = match live() {
        Ok(kbps) => kbps,
        Err(error) => {
            return TrialOutcome {
                undo,
                live_kbps: 0,
                result: Err(TrialError::Failed(error)),
            };
        }
    };
    let result = match trial.begin(undo, live_kbps) {
        Ok(target) => set(target).map_err(TrialError::Failed),
        Err(refused) => Err(TrialError::Refused(refused)),
    };
    TrialOutcome {
        undo,
        live_kbps,
        result,
    }
}
