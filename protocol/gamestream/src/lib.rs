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
pub(crate) mod pairing;
pub mod roaming;
pub mod rtsp;
pub mod sdp;
pub(crate) mod session;
pub mod video;
