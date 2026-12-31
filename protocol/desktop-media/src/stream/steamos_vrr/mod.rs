//! SteamOS and Steam Deck Gamescope VRR safeguard:
//! - [`overlay_warning`]: non-blocking pre-launch and Stream Doctor hint when VRR is enabled under
//!   SteamOS Gamescope while Steam's Performance Overlay (MangoApp) is confirmed Off (level 0).

pub mod overlay_warning;
