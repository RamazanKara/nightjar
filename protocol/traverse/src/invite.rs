//! What an invite link's secret becomes, the same on the host and in Nightjar
//! (`rubylight_protocol::invite_uri`):
//!
//! - **v1** (read-only compatibility for older hosts): HKDF-SHA256 under `rubylight internet play v1`.
//! - **v2** (all new invites): HKDF-SHA256 under the separate domain `rubylight invite v2`,
//!   deriving the OpenDHT rendezvous secret (`dht`), the 128-bit PAKE PIN (`pake`), the host-held
//!   visual-code key (`code`), and optional introduction-server AEAD/punch keys. The 6-digit
//!   visual code binds `(code_key, host_cert_sha256, client_cert_sha256, host_nonce)` after
//!   `fp`-pinned TLS, so no offline grinding or v2->v1 downgrade is possible.

use crate::crypto::{derive, derive_key, Key};
use ring::{hkdf, hmac};

/// The passphrase every invite pairing sends with its PIN. The PIN carries the secret; the host
/// finds the invite by trying each live one.
pub const PASSPHRASE: &str = "invite";

/// Dedicated HKDF salt for Invite v2, separating every v2 key from v1's `rubylight internet play v1`.
const DOMAIN_V2: &[u8] = b"rubylight invite v2";
/// HMAC key domain for deriving a 10-byte introduction-server invite id from a host token.
const INVITE_ID_DOMAIN_V2: &[u8] = b"rubylight invite id v2";

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn derive_v2(secret: &[u8], parts: &[&[u8]], out: &mut [u8]) {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, DOMAIN_V2).extract(secret);
    prk.expand(parts, Len(out.len()))
        .and_then(|okm| okm.fill(out))
        .expect("HKDF-SHA256 output within 255 blocks");
}

fn derive_key_v2(secret: &[u8], parts: &[&[u8]]) -> Key {
    let mut key = [0u8; 32];
    derive_v2(secret, parts, &mut key);
    key
}

/// Legacy v1: the secret the invite's rendezvous runs on.
pub fn rendezvous_secret(link_secret: &Key) -> Key {
    derive_key(link_secret, b"invite", b"rendezvous")
}

/// Legacy v1: the one-time pairing PIN (32 hex digits / 128 bits).
pub fn pairing_pin(link_secret: &Key) -> String {
    let mut pin = [0; 16];
    derive(link_secret, b"invite", b"pairing pin", &mut pin);
    pin.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Invite v2: OpenDHT/Traverse rendezvous secret derived under `rubylight invite v2`.
pub fn rendezvous_secret_v2(link_secret: &Key) -> Key {
    derive_key_v2(link_secret, &[b"dht"])
}

/// Invite v2: 128-bit PAKE PIN (32 lowercase hex chars) derived under `rubylight invite v2`.
pub fn pairing_pin_v2(link_secret: &Key) -> String {
    let mut pin = [0u8; 16];
    derive_v2(link_secret, &[b"pake"], &mut pin);
    pin.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Invite v2: host-held key for deriving per-connection visual codes without retaining raw `k`.
pub fn code_key_v2(link_secret: &Key) -> Key {
    derive_key_v2(link_secret, &[b"code"])
}

/// Invite v2: 6-digit numeric check code (`"000000"..="999999"`) bound to the host's pinned leaf
/// certificate SHA-256, the client's proven TLS leaf certificate SHA-256, and the fresh 128-bit
/// `host_nonce` issued over `fp`-pinned TLS after `client_fp` is committed.
pub fn confirmation_code(
    code_key: &Key,
    host_fp: &[u8; 32],
    client_fp: &[u8; 32],
    host_nonce: &[u8; 16],
) -> String {
    let mut raw = [0u8; 8];
    derive_v2(
        code_key,
        &[b"invite-code-v2", host_fp, client_fp, host_nonce],
        &mut raw,
    );
    let value = u64::from_be_bytes(raw) % 1_000_000;
    format!("{value:06}")
}

/// Formats a 6-digit code as `"482-917"` for display.
pub fn format_code(six_digits: &str) -> String {
    if six_digits.len() == 6 && six_digits.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}", &six_digits[..3], &six_digits[3..])
    } else {
        six_digits.to_owned()
    }
}

/// Normalizes user-entered or formatted code (`"482-917"`, `"482 917"`, `"482917"`) to 6 ASCII digits.
pub fn normalize_code(input: &str) -> Option<String> {
    let clean: String = input
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '\t'))
        .collect();
    (clean.len() == 6 && clean.bytes().all(|b| b.is_ascii_digit())).then_some(clean)
}

/// Invite v2: 10-byte introduction-server invite identifier derived from the host-only `token`.
pub fn invite_id_v2(host_token: &[u8; 16]) -> [u8; 10] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, INVITE_ID_DOMAIN_V2);
    let tag = hmac::sign(&key, host_token);
    let mut id = [0u8; 10];
    id.copy_from_slice(&tag.as_ref()[..10]);
    id
}

/// Invite v2: ChaCha20-Poly1305 key sealing a client's `Knock` payload to the host.
pub fn intro_knock_key(link_secret: &Key, invite_id: &[u8; 10]) -> Key {
    derive_key_v2(link_secret, &[b"intro-knock", invite_id])
}

/// Invite v2: ChaCha20-Poly1305 key sealing the host's `Answer` endpoint payload to the client.
pub fn intro_answer_key(link_secret: &Key, invite_id: &[u8; 10]) -> Key {
    derive_key_v2(link_secret, &[b"intro-answer", invite_id])
}

/// Invite v2: 8-byte punch tag for one introduction knock.
pub fn intro_punch_tag(link_secret: &Key, invite_id: &[u8; 10], knock_id: &[u8; 16]) -> [u8; 8] {
    let mut tag = [0u8; 8];
    derive_v2(link_secret, &[b"intro-punch", invite_id, knock_id], &mut tag);
    tag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_derived_values_are_stable_distinct_and_hide_the_secret() {
        let secret = [7u8; 32];
        let rendezvous = rendezvous_secret(&secret);
        let pin = pairing_pin(&secret);
        assert_eq!(rendezvous, rendezvous_secret(&secret));
        assert_eq!(pin, pairing_pin(&secret));
        assert_eq!(pin.len(), 32);
        assert!(pin.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(rendezvous, secret);
        assert!(!pin.contains("0707"));
        assert_ne!(rendezvous_secret(&[8; 32]), rendezvous);
        assert_ne!(pairing_pin(&[8; 32]), pin);
    }

    #[test]
    fn v2_keys_are_domain_separated_from_v1_and_code_binds_every_input() {
        let secret = [0x42u8; 32];
        let r2 = rendezvous_secret_v2(&secret);
        let p2 = pairing_pin_v2(&secret);
        let ck = code_key_v2(&secret);
        assert_ne!(r2, rendezvous_secret(&secret), "v2 dht must differ from v1");
        assert_ne!(p2, pairing_pin(&secret), "v2 pin must differ from v1");
        assert_ne!(ck, secret);
        assert_ne!(ck, r2);
        assert_eq!(p2.len(), 32);
        assert!(p2.bytes().all(|b| b.is_ascii_hexdigit()));

        let host_fp = [1u8; 32];
        let client_fp = [2u8; 32];
        let nonce = [3u8; 16];
        let code = confirmation_code(&ck, &host_fp, &client_fp, &nonce);
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(code, confirmation_code(&ck, &host_fp, &client_fp, &nonce));

        // Flipping any bit in code_key, host_fp, client_fp, or host_nonce changes the derivation.
        let mut ck_b = ck;
        ck_b[0] ^= 1;
        let mut h_b = host_fp;
        h_b[0] ^= 1;
        let mut c_b = client_fp;
        c_b[0] ^= 1;
        let mut n_b = nonce;
        n_b[0] ^= 1;
        assert_ne!(confirmation_code(&ck_b, &host_fp, &client_fp, &nonce), code);
        assert_ne!(confirmation_code(&ck, &h_b, &client_fp, &nonce), code);
        assert_ne!(confirmation_code(&ck, &host_fp, &c_b, &nonce), code);
        assert_ne!(confirmation_code(&ck, &host_fp, &client_fp, &n_b), code);

        let formatted = format_code(&code);
        assert_eq!(formatted.len(), 7);
        assert_eq!(&formatted[3..4], "-");
        assert_eq!(normalize_code(&formatted), Some(code.clone()));
        assert_eq!(normalize_code(&format!("{} {}", &code[..3], &code[3..])), Some(code));
        assert_eq!(normalize_code("12345"), None);
        assert_eq!(normalize_code("12345a"), None);

        let id = invite_id_v2(&[9u8; 16]);
        assert_ne!(id, invite_id_v2(&[10u8; 16]));
        assert_ne!(intro_knock_key(&secret, &id), intro_answer_key(&secret, &id));
        assert_ne!(
            intro_punch_tag(&secret, &id, &[1; 16]),
            intro_punch_tag(&secret, &id, &[2; 16])
        );
    }
}
