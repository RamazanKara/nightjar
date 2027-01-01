//! Device events and the shared input queue, with the original packet API for existing clients.

pub mod event;
pub mod queue;
pub mod shortcuts;
#[doc(hidden)]
pub mod speaker;
pub mod touchpad;

pub use event::InputEvent;
pub use queue::InputError;
