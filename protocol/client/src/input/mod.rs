//! Device events and the shared input queue, with the original packet API for existing clients.

pub mod event;
pub mod queue;
pub mod shortcuts;
pub(crate) mod speaker;
pub mod touchpad;

pub(crate) use crate::gamestream::input::encoder;
pub use crate::gamestream::input::{microphone, packets};
pub use event::InputEvent;
pub use queue::{InputError, InputPacket, InputQueue};
