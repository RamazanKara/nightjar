//! GameStream requests and replies on the shared TLS transport.
pub use nightjar_engine::http::*;
pub use crate::launch_warning;
use crate::launch;
pub type HostClient = Client<launch::GameStream>;
pub use launch::{
    CONFIRM_REPLACE, CORE_LAUNCH_PARAMETERS, HostDisplay, LaunchRequest, Launched,
    SessionTicket, asks_to_confirm_replace, asks_to_confirm_terminate, is_role_completed,
    is_terminate_completed, parse_launch_reply, random_ri_key,
};
pub use launch_warning::LaunchWarning;

#[cfg(test)]
mod fuzz_tests;
#[doc(hidden)]
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
