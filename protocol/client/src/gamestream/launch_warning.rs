//! A host's launch warning: `<clientWarning>` (a code) and `<clientWarningMessage>` (plain text)
//! in a successful `/launch` or `/resume` reply, read strictly so a hostile host can only show
//! a short plain-text notice. A reply that breaks any rule loses its warning, never its launch.
//!
//! Validation and text cleaning live in [`rubylight_protocol::launch_warning`] so host and client
//! share one definition.

use crate::http::xml::Element;
pub use rubylight_protocol::launch_warning::{
    CODE, LAUNCH_MONITOR_NOT_ALLOWED, LAUNCH_MONITOR_UNAVAILABLE, MAX_CODE_BYTES, MAX_LINE_BREAKS,
    MAX_MESSAGE_BYTES, MESSAGE, PAIR_CONTROLLERS, STEAM_ACCOUNT_KEPT,
    VIRTUAL_DISPLAY_DISABLED_BY_CLIENT, VIRTUAL_DISPLAY_UNAVAILABLE, code, is_control_or_format,
    message,
};

/// A reply longer than this carries no warning.
pub const MAX_REPLY_BYTES: usize = 16 * 1024;

/// A warning to show once after the stream connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchWarning {
    /// The host's code: a known one ([`VIRTUAL_DISPLAY_UNAVAILABLE`]) or any future one.
    pub code: String,
    /// The host's message, cleaned; `None` when the host sent none or an unusable one, and the
    /// app shows its own text for a known code.
    pub message: Option<String>,
}

/// The warning in a successful reply (`raw`, already parsed as `root`), or `None`.
pub fn parse(raw: &str, root: &Element) -> Option<LaunchWarning> {
    if raw.len() > MAX_REPLY_BYTES || raw.contains("<!DOCTYPE") || raw.contains("<!ENTITY") {
        return None;
    }
    let codes: Vec<&Element> = root.elements().filter(|e| e.name == CODE).collect();
    let messages: Vec<&Element> = root.elements().filter(|e| e.name == MESSAGE).collect();
    // A message without a code is ignored; a repeated tag voids the warning.
    let [code] = codes.as_slice() else {
        return None;
    };
    if messages.len() > 1 || code.elements().next().is_some() {
        return None;
    }
    let message = match messages.first() {
        Some(element) if element.elements().next().is_some() => return None,
        Some(element) => self::message(&element.text()),
        None => None,
    };
    Some(LaunchWarning {
        code: self::code(&code.text())?,
        message,
    })
}

#[cfg(test)]
#[path = "launch_warning_tests.rs"]
mod tests;
