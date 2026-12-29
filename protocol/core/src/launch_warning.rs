//! Launch warning validation and text cleaning shared by host and client.
//!
//! A successful `/launch` or `/resume` reply may carry `<clientWarning>` (a short code) and
//! `<clientWarningMessage>` (plain text). Both sides run the same rules so a warning the host
//! emits always passes client validation and a hostile host can only show short plain text.
//!
//! The element names and known codes match Vibepollo (Nonary's Sunshine fork, GPL-3.0) and its
//! moonlight-qt client for interoperability; this implementation is written independently.

use alloc::borrow::ToOwned;
use alloc::string::String;

/// The longest message, in UTF-8 bytes, after cleaning; a longer one is dropped, not cut.
pub const MAX_MESSAGE_BYTES: usize = 512;
/// Line breaks kept in a message; later ones become spaces.
pub const MAX_LINE_BREAKS: usize = 3;
/// The longest code: lower-case ASCII letters, digits and `_`.
pub const MAX_CODE_BYTES: usize = 64;

/// XML element name for the warning code.
pub const CODE: &str = "clientWarning";
/// XML element name for the warning message.
pub const MESSAGE: &str = "clientWarningMessage";
/// The virtual display driver was unavailable, so the stream shows a physical display.
pub const VIRTUAL_DISPLAY_UNAVAILABLE: &str = "virtual_display_unavailable";
/// The client asked for the physical display over the host's virtual display setting.
pub const VIRTUAL_DISPLAY_DISABLED_BY_CLIENT: &str = "virtual_display_disabled_by_client";
/// The game runs in the Steam account the PC is signed in to, not in the one chosen for the
/// device. The message says why. Rubylight's own code.
pub const STEAM_ACCOUNT_KEPT: &str = "steam_account_kept";

/// The monitor the launch named (`rlLaunchMonitor`) is not on, so the stream shows the host's
/// choice. Rubylight's own code.
pub const LAUNCH_MONITOR_UNAVAILABLE: &str = "launch_monitor_unavailable";
/// The launch named a monitor (`rlLaunchMonitor`), but its device may not choose one, so the stream
/// shows the host's choice. Rubylight's own code.
pub const LAUNCH_MONITOR_NOT_ALLOWED: &str = "launch_monitor_not_allowed";

/// A shared-display game pair started with fewer than two controller slots.
pub const PAIR_CONTROLLERS: &str = "split_game_controllers";

/// A code made only of `[a-z0-9_]`, 1 to 64 bytes; anything else is rejected.
pub fn code(raw: &str) -> Option<String> {
    let raw = raw.trim();
    (!raw.is_empty()
        && raw.len() <= MAX_CODE_BYTES
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then(|| raw.to_owned())
}

/// Plain text fit to show: control and format characters removed (except ZWJ and ZWNJ, which
/// some scripts need), `\r`, tabs and Unicode line and paragraph separators normalised, at most
/// three line breaks, trimmed. Text with markup (`<` or `>`), empty text and text over 512 bytes
/// are rejected.
pub fn message(raw: &str) -> Option<String> {
    if raw.contains(['<', '>']) {
        return None;
    }
    let mut text = String::with_capacity(raw.len().min(MAX_MESSAGE_BYTES * 4));
    let mut breaks = 0;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let c = match c {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\r' | '\n' | '\u{2028}' | '\u{2029}' => '\n',
            '\t' => ' ',
            c if is_control_or_format(c) => continue,
            c => c,
        };
        if c == '\n' {
            breaks += 1;
            text.push(if breaks <= MAX_LINE_BREAKS { '\n' } else { ' ' });
        } else {
            text.push(c);
        }
        if text.len() > MAX_MESSAGE_BYTES * 4 {
            return None;
        }
    }
    let text = text.trim();
    (!text.is_empty() && text.len() <= MAX_MESSAGE_BYTES).then(|| text.to_owned())
}

/// Unicode general categories Cc and Cf, except ZWNJ (U+200C) and ZWJ (U+200D).
pub fn is_control_or_format(c: char) -> bool {
    matches!(
        c as u32,
        0x00..=0x1F
            | 0x7F..=0x9F
            | 0xAD
            | 0x600..=0x605
            | 0x61C
            | 0x6DD
            | 0x70F
            | 0x890..=0x891
            | 0x8E2
            | 0x180E
            | 0x200B
            | 0x200E..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}
