//! Input: keyboard, text, mouse, scroll, controllers, touch, pen, controller touch, motion
//! and battery, sent as `0x0206` messages on the encrypted control stream, plus microphone
//! datagrams.
//!
//! Ported from moonlight-common-c's `InputStream.c` and `Input.h` (GPL-3.0, Cameron Gutman
//! and contributors) with Nightjar's bughunt-input and network-grace-input patches.

pub(crate) mod encoder;
pub mod microphone;
pub mod packets;
mod repeat;
pub mod queue;
pub use encoder::{InputPacket, InputQueue};
pub use nightjar_engine::input::{InputError, InputEvent, event, shortcuts, touchpad};
#[doc(hidden)]
pub use nightjar_engine::input::speaker;

#[cfg(test)]
mod touchpad_tests;

#[cfg(test)]
mod shortcuts_tests;
