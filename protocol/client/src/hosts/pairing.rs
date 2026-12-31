//! Unified pairing, unpairing, PIN generation, certificate mismatch checks, and link-pairing
//! classification over [`HostClient`] and [`nightjar_policy::hosts::pairing`].

use nightjar_policy::hosts::{
    PairFailureKind, PairFailureState, UnpairFailureKind, already_paired, classify_pairing_failure,
    classify_pairing_http_refusal, classify_unpair, pairing_refused_status,
};
use ring::rand::{SecureRandom, SystemRandom};
use rubylight_protocol::pairing_uri::PairingUri;

use super::HostEntry;
use crate::http::{
    Error, HostClient, InfoPath, PairFailure, PairResult, PairStep, certificate_sha256_der,
    certificate_sha256_pem, pem_decode_certificate,
};

/// Cryptographically random 4-digit pairing PIN (`"0000"`..`"9999"`), returning an error if
/// the OS random source fails.
pub fn try_random_pin() -> Result<String, &'static str> {
    let mut bytes = [0u8; 4];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "system RNG failed while generating pairing PIN")?;
    let val = u32::from_le_bytes(bytes) % 10_000;
    Ok(format!("{val:04}"))
}

/// Cryptographically random 4-digit pairing PIN (`"0000"`..`"9999"`).
pub fn random_pin() -> String {
    try_random_pin().expect("system RNG failed while generating pairing PIN")
}

/// Whether `server_certificate_pem` is present and pins a certificate whose SHA-256 differs from
/// `certificate_sha256` (unparseable PEM is treated as a different certificate).
pub fn pins_another_pem(
    server_certificate_pem: Option<&str>,
    certificate_sha256: &[u8; 32],
) -> bool {
    server_certificate_pem
        .is_some_and(|pem| certificate_sha256_pem(pem).as_ref() != Some(certificate_sha256))
}

/// Secret material for pairing a host client.
#[derive(Clone, Debug)]
pub enum PairSecret {
    Pin(String),
    OneTime { pin: String, passphrase: String },
    Link(Box<PairingUri>),
}

/// Classifies a completed [`PairResult`] into `Ok(pem)` or typed [`PairFailureKind`].
pub fn pair_outcome_kind(
    result: PairResult,
    from_link: bool,
    one_time: bool,
) -> Result<String, PairFailureKind> {
    match result {
        PairResult::Paired {
            server_certificate_pem,
        } => Ok(server_certificate_pem),
        PairResult::PinWrong => Err(classify_pairing_failure(
            PairFailureState::PinWrong,
            from_link,
            one_time,
            false,
        )),
        PairResult::AlreadyInProgress => Err(PairFailureKind::AlreadyInProgress),
        PairResult::Failed(PairFailure::ServerSignature) => Err(PairFailureKind::ServerUnverified),
        PairResult::Failed(PairFailure::Declined(_)) => Err(PairFailureKind::Declined),
    }
}

/// Maps an [`Error`] from `pair` into either a fixed [`PairFailureKind`] or `None` when callers
/// should surface [`Error::to_string`] directly.
pub fn pair_error_kind(error: &Error) -> Option<PairFailureKind> {
    match error {
        Error::Io(_) => Some(PairFailureKind::Network),
        Error::CertificateMismatch => Some(PairFailureKind::LinkCertMismatch),
        _ => None,
    }
}

/// Classifies an unpair [`Error`] into [`UnpairFailureKind`].
pub fn unpair_error_kind(error: &Error) -> UnpairFailureKind {
    match error {
        Error::NotPaired => classify_unpair(None, true, false, false),
        Error::NotFound(_) => classify_unpair(Some(404), false, false, true),
        Error::Status { code, .. } => classify_unpair(Some(*code as u16), false, false, false),
        _ => classify_unpair(None, false, false, false),
    }
}

/// Checks current pair status on `client`, executes [`PairSecret`] pairing with full HTTP refusal
/// and `in_game` classification, and returns the paired host certificate DER bytes.
pub fn execute_pair_checked(
    client: &HostClient,
    secret: &PairSecret,
    has_pinned_cert: bool,
    in_game: bool,
    known_otherwise: &[String],
) -> Result<Vec<u8>, PairFailureKind> {
    pair_selected(
        client,
        secret,
        has_pinned_cert,
        in_game,
        known_otherwise,
        None,
        false,
    )
}

/// Pair the selected registry entry. Co-located siblings can report the same ID while
/// each has a different pin. A link may only name the selected entry's certificate.
pub fn execute_pair_for_entry(
    client: &HostClient,
    secret: &PairSecret,
    entry: &HostEntry,
    in_game: bool,
) -> Result<Vec<u8>, PairFailureKind> {
    let saved = entry.shared.server_certificate.as_deref();
    if let PairSecret::Link(link) = secret
        && (pins_another_pem(saved, &link.cert_sha256)
            || client.server_certificate_der() != entry.server_certificate_der())
    {
        return Err(PairFailureKind::LinkCertMismatch);
    }
    pair_selected(
        client,
        secret,
        saved.is_some(),
        in_game,
        &[],
        Some(entry.server_id()),
        entry.shared.pairs_by_pake,
    )
}

fn pair_selected(
    client: &HostClient,
    secret: &PairSecret,
    has_pinned_cert: bool,
    in_game: bool,
    known_otherwise: &[String],
    expected_id: Option<&str>,
    pairs_by_pake: bool,
) -> Result<Vec<u8>, PairFailureKind> {
    let from_link = matches!(secret, PairSecret::Link(_));
    let one_time = !matches!(secret, PairSecret::Pin(_));
    let map_err = |e: Error| match e {
        Error::Status { code, .. } if pairing_refused_status(code as u16) => {
            classify_pairing_http_refusal(from_link, one_time)
        }
        Error::CertificateMismatch => PairFailureKind::LinkCertMismatch,
        _ => PairFailureKind::Network,
    };

    let (info, path) = client.server_info_with_cert_check(true).map_err(map_err)?;
    if expected_id.is_some_and(|id| id.is_empty() || info.unique_id != id) {
        return Err(PairFailureKind::ServerUnverified);
    }
    if path == InfoPath::Pinned
        && already_paired(info.paired, from_link, has_pinned_cert)
        && let Some(cert_der) = client.server_certificate_der()
    {
        if let PairSecret::Link(link) = secret
            && certificate_sha256_der(&cert_der) != link.cert_sha256
        {
            return Err(PairFailureKind::LinkCertMismatch);
        }
        return Ok(cert_der);
    }
    if from_link && known_otherwise.contains(&info.unique_id) {
        return Err(PairFailureKind::LinkCertMismatch);
    }

    // A link names the certificate itself, so it may pair in either way.
    let only_pake = pairs_by_pake && !from_link;
    client.pair_only_by_pake(only_pake);
    let res = match secret {
        PairSecret::Pin(pin) => client.pair(&info, pin),
        PairSecret::OneTime { pin, passphrase } => {
            client.pair_with_passphrase(&info, pin, passphrase)
        }
        PairSecret::Link(link) => client.pair_with_link(&info, link),
    }
    .map_err(|e| match e {
        Error::NotFound(_) if only_pake => PairFailureKind::OlderWay,
        e => map_err(e),
    })?;

    match res {
        PairResult::Paired {
            server_certificate_pem,
        } => pem_decode_certificate(&server_certificate_pem).map_err(|_| PairFailureKind::Failed),
        PairResult::PinWrong => Err(classify_pairing_failure(
            PairFailureState::PinWrong,
            from_link,
            one_time,
            in_game,
        )),
        PairResult::AlreadyInProgress => Err(PairFailureKind::AlreadyInProgress),
        PairResult::Failed(PairFailure::ServerSignature) => Err(PairFailureKind::ServerUnverified),
        // Nobody types a PIN on the PC for a one-time code: refused at once, it was used, has
        // expired or was wrong.
        PairResult::Failed(PairFailure::Declined(PairStep::ServerCertificate)) if one_time => {
            Err(classify_pairing_http_refusal(from_link, one_time))
        }
        PairResult::Failed(PairFailure::Declined(_)) => Err(classify_pairing_failure(
            PairFailureState::Failed,
            from_link,
            one_time,
            in_game,
        )),
    }
}

/// Checks paired state, sends `/unpair`, and verifies the host reports unpaired afterward.
pub fn execute_unpair_verified(client: &HostClient) -> Result<(), UnpairFailureKind> {
    let (before, _) = client
        .server_info_with_cert_check(true)
        .map_err(|e| unpair_error_kind(&e))?;
    if !before.paired {
        return Err(UnpairFailureKind::NotPaired);
    }
    client.unpair().map_err(|e| unpair_error_kind(&e))?;
    let (after, _) = client
        .server_info_with_cert_check(true)
        .map_err(|e| unpair_error_kind(&e))?;
    if !after.paired {
        Ok(())
    } else {
        Err(UnpairFailureKind::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_pin_is_four_ascii_digits() {
        for _ in 0..10 {
            let pin = random_pin();
            assert_eq!(pin.len(), 4);
            assert!(pin.chars().all(|c| c.is_ascii_digit()));
        }
    }

    #[test]
    fn pair_and_unpair_classifications_match_policy() {
        assert_eq!(
            pair_outcome_kind(PairResult::PinWrong, false, true),
            Err(PairFailureKind::OneTimePinWrong)
        );
        assert_eq!(
            pair_outcome_kind(PairResult::PinWrong, false, false),
            Err(PairFailureKind::PinWrong)
        );
        assert_eq!(
            pair_outcome_kind(PairResult::PinWrong, true, true),
            Err(PairFailureKind::LinkPinWrong)
        );
        assert_eq!(
            unpair_error_kind(&Error::Status {
                code: 401,
                message: "Unauthorized".into()
            }),
            UnpairFailureKind::NotPaired
        );
        assert_eq!(
            unpair_error_kind(&Error::Io(std::io::ErrorKind::TimedOut.into())),
            UnpairFailureKind::Failed
        );
    }
}
