//! Unified host registry (`hosts.json`), per-host metadata (`host_meta.json`), and client
//! pairing identity (`identity.json`) persistence shared across Desktop and Android.

pub mod applist;
pub mod beside;
pub mod client_pool;
pub mod library;
pub mod manager;
mod manager_ops;
mod manager_poll;
pub mod moonlight;
pub mod pairing;
pub mod poll;
pub mod power;
pub mod siblings;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_away;
#[cfg(test)]
mod tests_beside;
#[cfg(test)]
mod tests_moonlight;
#[cfg(test)]
mod tests_regressions;
#[cfg(test)]
mod tests_siblings;

pub use nightjar_engine::hosts::*;
