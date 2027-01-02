//! Nightjar for Samsung Tizen TVs: compiles Nightjar's own Rust streaming engine
//! (`nightjar-core`, `nightjar-engine`, `nightjar-gamestream`, `nightjar-policy`,
//! `rubylight-wire`, `rubylight-protocol`) to WebAssembly (`wasm32-wasip1`) with
//! Samsung TV sockets, clock, worker threading and `ElementaryMediaStreamSource`
//! hardware decoding behind small platform traits.

pub mod audio_pipeline;
pub mod discovery;
pub mod emss;
pub mod net_http;
pub mod platform;
pub mod stream_session;
pub mod video_pipeline;
pub mod wasm_api;
