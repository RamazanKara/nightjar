//! Rubylight wire formats, written once for the host and its clients.
//!
//! Both sides used to carry their own copy of each format: the host in `butterpollo-core`
//! (Rust), the Android client in C and C++. This crate is the single definition. It is
//! `no_std` with `alloc` and has no dependencies, so it builds into the Windows host as an
//! ordinary dependency and into the Android client as a static library through
//! `rubylight-protocol-ffi`.
#![no_std]

extern crate alloc;
// The property tests (fuzz.rs) run on std; the crate itself stays no_std.
#[cfg(test)]
extern crate std;

#[cfg(test)]
mod fuzz;

pub mod access;
pub mod audio_ext;
pub mod capture_latency;
pub mod clipboard_sync;
pub mod control;
pub mod controller_identity;
pub mod cursor_shape;
pub mod direct_input;
pub mod fec_gf16;
pub mod fec_report;
pub mod filename_safety;
pub mod frame_warp;
pub mod frame_warp_v2;
pub mod gamepad_override;
pub mod guests_changed;
pub mod hdr;
pub mod hdr_calibration;
pub mod ids;
pub mod input_repeat;
pub mod invite_uri;
pub mod keyboard_layout;
pub mod launch_curtain;
pub mod launch_warning;
pub mod mic;
pub mod motion_cover;
pub mod nvidia_enhance;
pub mod packed444;
pub mod pairing_uri;
pub mod party_audio;
pub mod pen;
pub mod phase_lock;
pub mod pipeline_rates;
pub mod play_uri;
pub mod present_clock;
pub mod ps_speaker_pcm;
pub mod pyrowave;
pub mod quick_suspend;
pub mod rate_change;
pub mod roaming;
pub mod rtsp_parallel;
pub mod running_game;
pub mod screen_change;
pub mod session_cipher;
pub mod session_switch;
pub mod steam_controller;
pub mod stream_dvr;
pub mod text_input;
pub mod transport_feedback;
pub mod usb;
pub mod usbip;
pub mod video_packet;
pub mod wifi_keepawake;
