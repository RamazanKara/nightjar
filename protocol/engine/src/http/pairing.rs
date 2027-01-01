//! Pairing outcomes and the HTTP operations available to a pairing exchange.

use super::{Error, crypto, der};

/// How a pairing attempt ended, when the host answered every request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairResult {
    /// Paired; keep the certificate and pin it for HTTPS to this host.
    Paired {
        server_certificate_pem: String,
    },
    /// The host's proof did not match: the PIN typed on the host was not this one.
    PinWrong,
    /// Another device is pairing (the host sent no certificate).
    AlreadyInProgress,
    Failed(PairFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairFailure {
    /// The host answered `paired` 0 at this step.
    Declined(PairStep),
    /// The host's pairing secret was not signed by its certificate's key (a man in the middle).
    ServerSignature,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairStep {
    ServerCertificate,
    ClientChallenge,
    ServerChallengeResponse,
    ClientPairingSecret,
    PairChallenge,
}

/// The requests pairing makes; `HostClient` implements them over HTTP.
pub trait PairingTransport {
    /// `pair?updateState=1&{query}` over plain HTTP; `read_timeout` false waits indefinitely.
    fn pair_command(&mut self, query: &str, read_timeout: bool) -> Result<String, Error>;
    /// `pair?updateState=1&phrase=pairchallenge` over HTTPS with the pinned certificate.
    fn pair_challenge(&mut self) -> Result<String, Error>;
    fn pin_server_certificate(&mut self, der: &[u8]) -> Result<(), Error>;
    /// Unpair over HTTPS (the client certificate is registered by then).
    fn unpair(&mut self) -> Result<(), Error>;
    /// Unpair over HTTP, which ends an unfinished pairing on the host.
    fn cancel_pairing(&mut self) -> Result<(), Error>;
}

/// The OTP hash Apollo and Artemis use: SHA-256 of PIN, salt as hex and passphrase.
#[doc(hidden)]
pub fn one_time_pin_auth(pin: &str, salt: &[u8], passphrase: &str) -> String {
    der::hex_encode(&crypto::sha256(
        format!("{pin}{}{passphrase}", der::hex_encode(salt)).as_bytes(),
    ))
}
