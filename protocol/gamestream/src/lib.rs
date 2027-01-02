//! Frozen Moonlight compatibility protocol. Compatibility and security fixes only, pinned by
//! the recordings in client/tests/gamestream.
//!
//! Moonlight's protocol: pairing, the launch query and its reply, RTSP and SDP, its receivers and
//! its packet formats. Only what chooses the protocol names this module; the apps use the older
//! paths (`http`, `rtsp`, `sdp`, `video`, `audio`, `control`, `input`).

pub mod audio;
pub mod control;
pub mod crypto;
pub mod fec;
pub mod input;
pub(crate) mod launch;
pub mod launch_warning;
#[doc(hidden)]
pub mod pairing;
pub mod roaming;
pub mod rtsp;
pub mod sdp;
#[doc(hidden)]
pub mod session;
pub mod video;
pub mod connect;
pub mod fec_gf16;
pub mod http;

use nightjar_engine::{frame_warp, hang, internet, priority, stream_settings};
#[cfg(test)]
use nightjar_engine::{color, usb};

#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod color_tests;
