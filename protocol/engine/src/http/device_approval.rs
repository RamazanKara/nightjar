//! Device pairing approval DTOs (implemented in `nightjar_policy::http`).

pub use nightjar_policy::http::{
    FEATURE_PAIRING_APPROVE, PairingApprove, PairingApproved, PairingDeny, PairingRequest,
    PairingRequests, valid_pairing_pin,
};
