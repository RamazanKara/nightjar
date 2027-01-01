//! Nightjar's client streaming engine, shared by the Android app and the desktop clients.
//! The plan and status are in internal/RUST_CORE.md.

pub mod audio;
pub mod backup;
pub mod color;
pub mod connect;
pub mod connectivity;
pub mod console;
pub mod control;
pub use gamestream::crypto;
pub mod fec;
pub mod fec_gf16;
pub mod frame_gen;
pub mod frame_warp;
pub mod frame_warp_v2;
pub(crate) mod gamestream;
pub mod motion_cover;
pub use nightjar_policy::full_chroma;
pub mod hang;
pub mod host_loss;
pub mod hosts;
pub mod http;
pub mod input;
pub mod internet;
pub mod invite;
pub mod mdns;
pub mod pin_lock;
pub mod priority;
pub mod report;
pub mod reprojection;
pub use gamestream::roaming;
pub mod route;
pub use gamestream::{rtsp, sdp};
pub mod session;
pub mod sharp_color;
pub mod stream_settings;
pub mod stun;
pub use nightjar_policy::tile;
pub mod timing_record;
pub mod update;
pub mod usb;
pub mod video;
pub mod wake_relay;
pub mod wol;
pub mod work_audio;
pub mod work_clipboard;
pub mod work_connection;
mod work_consent;
pub mod work_files;
pub mod work_input;
pub mod work_picture;
pub mod work_video;
pub mod work_webauthn;
pub mod workspaces;

#[cfg(test)]
mod fuzz_tests;
