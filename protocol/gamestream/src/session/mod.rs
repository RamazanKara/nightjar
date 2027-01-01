//! GameStream startup, socket ownership, receiver threads and route changes.

pub(crate) mod audio_recv;
pub(crate) mod microphone;
pub(crate) mod parts;
pub(crate) mod ping;
pub(crate) mod roam;
pub(crate) mod start;
mod trace;
pub(crate) mod video_recv;

use microphone::Microphone;
