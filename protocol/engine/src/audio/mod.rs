//! Audio output, codec framing, statistics and the existing receiver API.

mod output;
pub mod passthrough;

pub use output::{AudioOutput, AudioStats};
