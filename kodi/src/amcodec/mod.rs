//! Amlogic's hardware video decoder on CoreELEC.
//!
//! Ported from Punktfunk `crates/codec/pf-amcodec/src/lib.rs` (MIT OR Apache-2.0, used under MIT).
//! Copyright (c) 2026 unom - Enrico Bühler
//! Changed by Rubylight, 2027-01-01: standalone zero-dependency module for `nightjar-kodi`
//! (never linked into iOS, iPadOS or Apple TV targets), with the TV-stick multi-slice HEVC
//! kernel-panic guard enabled by default.
//!
//! The kernel decodes and shows the picture itself: an access unit written to an
//! `/dev/amstream_*` port comes out on the video plane, under the framebuffer the UI draws in.
//! No picture ever reaches the caller. The same device nodes and request codes serve the 4.9
//! kernel of CoreELEC 21 and the 5.15 kernel of CoreELEC 22, so one 64-bit program runs on both.

pub mod hevc;
mod profile;

#[cfg(target_os = "linux")]
mod decoder;

/// Video codec supported by Amlogic's hardware decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
    Av1,
}

pub use profile::{Caps, Limits, parse_profile};

#[cfg(target_os = "linux")]
pub use decoder::{
    Config, Decoder, Knobs, Rect, V4l2Buffer, VIDIOC_DQBUF, VIDIOC_QBUF, axis, caps, place,
};
