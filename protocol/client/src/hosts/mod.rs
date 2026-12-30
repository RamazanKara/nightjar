//! Unified host registry (`hosts.json`), per-host metadata (`host_meta.json`), and client
//! pairing identity (`identity.json`) persistence shared across Desktop and Android.

pub mod applist;
pub mod beside;
pub mod client_pool;
pub mod identity;
pub mod io;
pub mod library;
pub mod manager;
mod manager_ops;
mod manager_poll;
pub mod meta;
pub mod moonlight;
pub mod pairing;
pub mod poll;
pub mod power;
pub mod siblings;
pub mod store;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_away;
#[cfg(test)]
mod tests_beside;
#[cfg(test)]
mod tests_moonlight;
#[cfg(test)]
mod tests_regressions;
#[cfg(test)]
mod tests_siblings;

pub use identity::{IdentityStore, LoadedIdentity};
pub use meta::{HostMetaEntry, HostMetaStore};
pub use nightjar_policy::hosts::{
    ALIAS_MAX_CHARS, ALL_PACKED_MODES, EndpointSlot, HostCapabilitiesSnapshot, HostNames,
    HostNotice, HostNoticesState, HostPackedEntry, HostPackedModesState, IdentityFile,
    NOTICE_FRAME_WARP_UNAVAILABLE, NOTICE_PACKED_UNAVAILABLE, NOTICE_PYROWAVE_FALLBACK,
    PinnedAddress, SharedHostFields, keep_readable_hosts,
};
pub use store::{HostEntry, HostStore};
