//! Control commands, events and the session handle. Existing protocol paths stay available.

pub mod clipboard_sync;
mod handle;
pub mod haptics;
pub(crate) mod model;
pub mod party_audio;

pub use crate::gamestream::control::{driver, events, messages, negotiation, ps_speaker, session, wire};
pub use handle::ControlHandle;
pub use model::{
    ClientMessage, ConnectionStatus, ControlEvent, CursorShape, FrameFecStatus, HdrMetadata, SendError,
};
pub use negotiation::HostCapabilities;
pub use session::{ControlSession, Outgoing, SessionOptions};
pub use wire::{Delivery, channel, ptype};
