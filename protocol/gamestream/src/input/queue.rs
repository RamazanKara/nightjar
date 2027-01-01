//! The shared queue with GameStream's packet encoder.
pub use super::encoder::{InputPacket, InputQueue};
pub(crate) use super::encoder::InputBatch;
pub use nightjar_engine::input::queue::*;

#[cfg(test)]
use crate::control::{HostCapabilities, channel};
#[cfg(test)]
use crate::input::event::{Delivery, InputEvent, touch_event};
#[cfg(test)]
use std::time::{Duration, Instant};
#[cfg(test)]
mod tests;

#[cfg(test)]
mod hold_tests;

#[cfg(test)]
mod poll_tests;
