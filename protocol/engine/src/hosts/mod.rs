//! Host records, identity, persistence and cancellation of pending requests.
#[doc(hidden)]
pub mod cancel;
pub mod identity;
pub mod io;
pub mod meta;
pub mod store;

pub use identity::{IdentityStore, LoadedIdentity};
pub use meta::{HostMetaEntry, HostMetaStore};
pub use nightjar_policy::hosts::{
    ALIAS_MAX_CHARS, ALL_PACKED_MODES, EndpointSlot, HostCapabilitiesSnapshot, HostNames,
    HostNotice, HostNoticesState, HostPackedEntry, HostPackedModesState, IdentityFile,
    NOTICE_FRAME_WARP_UNAVAILABLE, NOTICE_PYROWAVE_FALLBACK, PinnedAddress, SharedHostFields,
    keep_readable_hosts,
};
pub use store::{HostEntry, HostStore};
