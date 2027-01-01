//! Couch Party Audio over the native API v1 (`GET`/`POST /api/native/v1/audio/party`).

use super::native::{ACTION_READ_TIMEOUT, MAX_JSON_BYTES};
use super::native_api::party_audio::{PartyAudioState, PartyAudioWrite};
use super::{Error, READ_TIMEOUT};

impl<P> crate::http::Client<P> {
    /// `GET /audio/party`: reads the caller's live mix, party slots, and PC speaker output state.
    pub fn party_audio(&self) -> Result<PartyAudioState, Error> {
        self.native("audio/party", None, MAX_JSON_BYTES, READ_TIMEOUT)
    }

    /// `POST /audio/party`: updates the caller's own mix, per-guest overrides, or (owner only)
    /// host PC speaker mirror output.
    pub fn write_party_audio(&self, write: &PartyAudioWrite) -> Result<PartyAudioState, Error> {
        let body = serde_json::to_vec(write)
            .map_err(|error| Error::Malformed(format!("encode party audio write: {error}")))?;
        self.native(
            "audio/party",
            Some(&body),
            MAX_JSON_BYTES,
            ACTION_READ_TIMEOUT,
        )
    }
}
