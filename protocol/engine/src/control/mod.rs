//! Control commands, events and the session handle. Existing protocol paths stay available.

pub mod clipboard_sync;
pub mod haptics;
#[doc(hidden)]
pub mod model;
pub mod party_audio;

pub use model::{
    ClientMessage, ConnectionStatus, ControlEvent, CursorShape, FrameFecStatus, HdrMetadata, SendError,
};
