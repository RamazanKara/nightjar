//! `SS_ENC_VIDEO`: each datagram is a 32-byte `ENC_VIDEO_HEADER` (12-byte IV, frame number,
//! 16-byte tag) followed by the AEAD-encrypted RTP packet (AES-128-GCM by default, or
//! ChaCha20-Poly1305 when `x-rl-cipher.choice:2` was negotiated), without associated data.

use ring::aead::{AES_128_GCM, Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, Tag, UnboundKey};

pub(super) struct Decryptor {
    cipher: LessSafeKey,
}

impl Decryptor {
    pub(super) fn new(key: &[u8; 16]) -> Self {
        let unbound = UnboundKey::new(&AES_128_GCM, key).expect("16-byte AES-128 key");
        Self {
            cipher: LessSafeKey::new(unbound),
        }
    }

    pub(super) fn new_chacha20(key: &[u8; 32]) -> Self {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, key).expect("32-byte ChaCha20 key");
        Self {
            cipher: LessSafeKey::new(unbound),
        }
    }

    /// Authenticates and decrypts one RTP payload in its original slot or an owned copy.
    pub(super) fn open(&self, header: &[u8], plain: &mut [u8]) -> Option<()> {
        let iv: [u8; 12] = header[..12].try_into().ok()?;
        let tag: [u8; 16] = header[16..32].try_into().ok()?;
        self.cipher
            .open_in_place_separate_tag(
                Nonce::assume_unique_for_key(iv),
                Aad::empty(),
                Tag::from(tag),
                plain,
                0..,
            )
            .ok()?;
        Some(())
    }
}
