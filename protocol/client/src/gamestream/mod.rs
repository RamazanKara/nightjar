//! Moonlight's protocol: pairing, the launch query and its reply, RTSP and SDP. Only what chooses
//! the protocol names this module; the apps use the older paths (`http`, `rtsp`, `sdp`).

pub(crate) mod launch;
pub mod launch_warning;
pub(crate) mod pairing;
pub mod rtsp;
pub mod sdp;
