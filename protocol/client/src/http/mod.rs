//! The public host client, bound to the protocol selected by this facade.
pub use nightjar_engine::http::*;
pub use nightjar_gamestream::http::{
    HostClient, launch_warning, LaunchWarning, CONFIRM_REPLACE, CORE_LAUNCH_PARAMETERS,
    HostDisplay, LaunchRequest, Launched, SessionTicket, asks_to_confirm_replace,
    asks_to_confirm_terminate, is_role_completed, is_terminate_completed,
    parse_launch_reply, random_ri_key,
};
#[cfg(test)]
mod tests;
#[cfg(test)]
mod route_tests;
