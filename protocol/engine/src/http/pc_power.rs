//! Host power/update DTOs (implemented in `nightjar_policy::http`).

pub use nightjar_policy::http::{
    FEATURE_RESTART, FEATURE_SHUTDOWN, FEATURE_UPDATE, HostUpdate, LateRefusal,
    POWER_TOKEN_REFRESH, PcPower, PcPowerOffer, PowerAvailability, PowerRequest, host_words,
    update_arrived,
};
