//! Stable English keys for the console, Nightjar's translation tables and
//! Android string resources. Keep provider data out of these messages.

const fn en(key: &'static str) -> &'static str {
    key
}

pub(super) const ZEROTIER_ID: &str = en("Enter a managed 16-digit ZeroTier network ID");
pub(super) const PROVIDER: &str =
    en("Choose Tailscale with its default or an HTTPS coordination server, or ZeroTier");
pub(super) const UNAVAILABLE: &str = en("Networks are unavailable");
pub(super) const PLATFORM: &str = en("Unsupported platform");
pub(super) const MISSING: &str = en("Network component is missing");
pub(super) const ENABLE: &str = en("Turn on Play over the internet first");
pub(super) const LIMIT: &str = en("Remove a network before adding another");
pub(super) const DUPLICATE: &str = en("Network already added");
pub(super) const DIRECTORY: &str = en("Cannot create network directory");
pub(super) const REMOVING: &str = en("Network is being removed");
pub(super) const REMOVED: &str = en("Network was removed");
pub(super) const SAVE: &str = en("Cannot save network");
pub(super) const COMPONENT: &str = en("Network component is unavailable");
pub(super) const AUTHORIZATION: &str =
    en("Network unavailable. Check authorization and the installed component.");
pub(super) const LOGIN: &str = en("Invalid sign-in address");
pub(super) const LOCK: &str = en("Cannot open network lock");
pub(super) const IN_USE: &str = en("Network is in use by another instance");
pub(super) const STOPPING: &str = en("Waiting for the network to stop. Local identity retained.");
pub(super) const OFF: &str = en("Play over the internet is off");
pub(super) const START: &str = en("Could not start network");
pub(super) const RESTART: &str = en("Restart to finish stopping the network");
pub(super) const FORGET: &str = en("Cannot remove network identity");
pub(super) const UNKNOWN: &str = en("Unknown network");
pub(super) const REMOVE: &str = en("Cannot remove saved network");
pub(super) const PENDING: &str =
    en("Removal pending. Local identity retained until shutdown completes.");
