//! Internal to the sibling Nightjar crates.
//! GameStream startup, socket ownership, receiver threads and route changes.

pub mod audio_recv;
pub mod microphone;
pub mod parts;
pub mod ping;
pub mod roam;
pub mod source_recovery;
pub mod start;
mod trace;
pub mod video_recv;

use microphone::Microphone;

pub use nightjar_engine::session::*;

#[cfg(test)]
pub mod video;
