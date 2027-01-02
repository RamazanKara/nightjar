//! Pure host record schemas, address slot parsing/sync, polling policy, power/update/pairing
//! state machines, invite helpers, per-host notice/mode/capability policies, and unreadable-host
//! sanitization shared across Nightjar clients.

pub mod address;
pub mod invite;
pub mod meta;
pub mod pairing;
pub mod poll;
pub mod power;
pub mod record;
pub mod sanitize;

pub use address::{
    DEFAULT_CONSOLE_PORT, DEFAULT_HTTP_PORT, EndpointSlot, HostSlots, MAX_FORMER_ADDRESSES,
    MAX_FORMER_IN_ALL, PinnedAddress, announced_addresses, clean_manual_address,
    drop_former_addresses, is_cgnat_ipv4, is_handed_out, is_link_local, is_overlay_ip,
    is_site_local_ip, is_site_local_ipv4, literal_ip, public_ipv4, sync_shared_from_slots,
    sync_slots_from_shared,
};
pub use invite::{
    DECLINED, EXPIRED, INTERNET_OFF, InviteErrorKind, KNOWN_PC, NEWER_VERSION, NOT_AN_INVITE,
    REFUSED, classify_invite_error, invite_claims_known_pc, invite_pc_reason,
    invite_refused_because, is_tunnel_address,
};
pub use meta::{
    ALL_PACKED_MODES, HostCapabilitiesSnapshot, HostNotice, HostNoticesState, HostPackedEntry,
    HostPackedModesState, NOTICE_DECK_MOTION_OFF, NOTICE_FRAME_WARP_UNAVAILABLE,
    NOTICE_PYROWAVE_FALLBACK,
};
pub use pairing::{
    PAIRING_WATCH_INTERVAL_MS, PairFailureKind, PairFailureState, PairingWatchCommand,
    PairingWatchFinish, PairingWatchTracker, PcReason, UnpairFailureKind, already_paired,
    classify_pairing_failure, classify_pairing_http_refusal, classify_unpair,
    pairing_refused_status, pc_pairing_reason, strip_bidi_controls,
};
pub use poll::{
    APPLIST_POLL_PERIOD_MS, APPLIST_RETRY_PERIOD_MS, CandidateSlot, EMPTY_APPLIST_THRESHOLD,
    HostReachState, INITIAL_POLL_TRIES, INTERNET_PLAY_READ_INTERVAL_MS,
    INTERNET_PLAY_RETRY_INTERVAL_MS, OFFLINE_POLL_TRIES, PATH_HEAD_START_MS, POLL_DATA_TTL_MS,
    PathPlan, PollErrorKind, PollOutcome, PollTupleState, ProbeCandidate,
    SERVERINFO_POLL_PERIOD_MS, Whereabouts, accept_applist_response, filter_probe_plan_for_vpn,
    has_non_wan_candidate, is_internet_play_read_due, is_internet_play_read_due_with_pending,
    is_wan_candidate, next_applist_interval_ms, path_plan, port_matches_active_address, probe_plan,
    probe_plan_with_extras, probe_plan_with_host_vpn, should_clear_cert_on_unpair,
};
pub use power::{
    PC_POWER_REFUSAL_POLL_MS, PC_POWER_REFUSAL_READS, PcPowerStepAction, PowerFailureKind,
    SLEEP_TOKEN_REFRESH_MS, SleepOfferState, SleepStepAction, SleepUnavailableReason, TokenStamp,
    UPDATE_MAX_WAIT_MS, UPDATE_POLL_MS, UPDATE_WAIT_MS, UpdateStepAction, UpdateTargetError,
    UpdateTracker, classify_sleep_unavailable, sleep_option, update_target,
};
pub use record::{
    ALIAS_MAX_CHARS, HostNames, IdentityFile, MISSED_DAYS_TO_DROP, SIBLING_OF, SharedHostFields,
    server_id, set_host_key,
};
pub use sanitize::keep_readable_hosts;

#[cfg(test)]
mod tests;
