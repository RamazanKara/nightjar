//! Idle-only paired measurements. Use a dedicated HostClient and cancel_pending_requests
//! on input, navigation or launch. Never share its cancellation state with a launch.
use super::HostClient;
use nightjar_policy::measurement::{Encoder, Link};

#[derive(Debug, serde::Serialize)]
pub struct PcFacts {
    pub fingerprint: String,
    pub pc: Vec<Encoder>,
}

impl HostClient {
    pub fn pc_facts(&self) -> Option<PcFacts> {
        None
    }

    /// Only call while pairing or on this PC's page and idle, with no local stream.
    pub fn short_link_check(&self, _metered: Option<bool>) -> Option<Link> {
        None
    }
}
