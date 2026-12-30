//! The paired, cancellable check of the wire budget for a future Auto stream.
use super::{HostCapabilities, HostClient};
use nightjar_policy::rate_check::AutoRate;

impl HostClient {
    /// Run on a dedicated, cancellable client while the PC's page is idle.
    /// True means a fresh answer is available, either positive or negative.
    pub fn check_auto_rate(&self, _caps: &HostCapabilities, _plan: &AutoRate) -> bool {
        // Until the transport is installed no host advertises this feature.
        false
    }
}
