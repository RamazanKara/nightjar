//! AES primitives of the Moonlight protocol: AES-128-GCM for the control stream (and
//! Sunshine's encrypted video and audio), AES-128-CBC for audio, microphone and the legacy
//! input stream.
//!
//! Ported from moonlight-common-c's `PlatformCrypto.c` and the IV rules in `ControlStream.c`
//! (GPL-3.0, Cameron Gutman and contributors).

// Without these the `aes` and `polyval` crates never use the ARMv8 crypto instructions, even on
// the phones that ask the host for encrypted video because they have them.
#[cfg(all(target_arch = "aarch64", not(all(aes_armv8, polyval_armv8))))]
compile_error!(
    "aarch64 builds need --cfg aes_armv8 --cfg polyval_armv8: run cargo from protocol/, whose .cargo/config.toml sets them"
);

use aes_gcm::AesGcm;
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::generic_array::GenericArray;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::aes::Aes128;
use ring::aead::{AES_128_GCM, Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, Tag, UnboundKey};

pub use rubylight_wire::crypto::{BLOCK_BYTES, CbcPadding, KEY_BYTES, TAG_BYTES, rikey_iv};

/// The launch's remote input key (`rikey`), which also keys the control stream.
pub type Key = [u8; KEY_BYTES];

/// Encryption or authentication failed, or a length was wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CryptoError;

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AES operation failed")
    }
}

impl std::error::Error for CryptoError {}

/// An AES-128-GCM key with its schedule expanded once. Takes the 12-byte IVs of Sunshine's
/// streams (through `ring`) and the 16-byte IVs of GFE's original encrypted control stream.
pub struct Gcm {
    iv12: LessSafeKey,
    iv16: AesGcm<Aes128, U16>,
}

/// A ChaCha20-Poly1305 key backed by `ring` (ARMv7/ARMv8 NEON/x86_64 SIMD) for clients
/// without hardware AES acceleration.
pub struct ChaCha(LessSafeKey);

impl ChaCha {
    pub fn new(key: &[u8; 32]) -> Self {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, key).expect("32-byte ChaCha20 key");
        Self(LessSafeKey::new(unbound))
    }

    pub fn seal_in_place(
        &self,
        iv: &[u8; 12],
        aad: &[u8],
        buffer: &mut [u8],
    ) -> Result<[u8; TAG_BYTES], CryptoError> {
        let tag = self
            .0
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(*iv), Aad::from(aad), buffer)
            .map_err(|_| CryptoError)?;
        tag.as_ref().try_into().map_err(|_| CryptoError)
    }

    pub fn seal(
        &self,
        iv: &[u8; 12],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<([u8; TAG_BYTES], Vec<u8>), CryptoError> {
        let mut buffer = plaintext.to_vec();
        let tag = self.seal_in_place(iv, aad, &mut buffer)?;
        Ok((tag, buffer))
    }

    pub fn open_into(
        &self,
        iv: &[u8; 12],
        aad: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
        buffer: &mut Vec<u8>,
    ) -> Result<(), CryptoError> {
        let tag: [u8; TAG_BYTES] = tag.try_into().map_err(|_| CryptoError)?;
        buffer.clear();
        buffer.extend_from_slice(ciphertext);
        self.0
            .open_in_place_separate_tag(
                Nonce::assume_unique_for_key(*iv),
                Aad::from(aad),
                Tag::from(tag),
                buffer,
                0..,
            )
            .map_err(|_| CryptoError)?;
        Ok(())
    }

    pub fn open(
        &self,
        iv: &[u8; 12],
        aad: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        let mut buffer = Vec::new();
        self.open_into(iv, aad, tag, ciphertext, &mut buffer)?;
        Ok(buffer)
    }
}

impl Gcm {
    pub fn new(key: &Key) -> Self {
        let unbound = UnboundKey::new(&AES_128_GCM, key).expect("16-byte AES-128 key");
        Self {
            iv12: LessSafeKey::new(unbound),
            iv16: AesGcm::new(key.into()),
        }
    }

    /// Encrypts `buffer` in place and returns the tag.
    pub fn seal_in_place(
        &self,
        iv: &[u8],
        buffer: &mut [u8],
    ) -> Result<[u8; TAG_BYTES], CryptoError> {
        match iv.len() {
            12 => {
                let iv: [u8; 12] = iv.try_into().map_err(|_| CryptoError)?;
                let tag = self
                    .iv12
                    .seal_in_place_separate_tag(
                        Nonce::assume_unique_for_key(iv),
                        Aad::empty(),
                        buffer,
                    )
                    .map_err(|_| CryptoError)?;
                tag.as_ref().try_into().map_err(|_| CryptoError)
            }
            16 => {
                let tag = self
                    .iv16
                    .encrypt_in_place_detached(GenericArray::from_slice(iv), b"", buffer)
                    .map_err(|_| CryptoError)?;
                Ok(tag.into())
            }
            _ => Err(CryptoError),
        }
    }

    /// Returns the tag and the ciphertext.
    pub fn seal(
        &self,
        iv: &[u8],
        plaintext: &[u8],
    ) -> Result<([u8; TAG_BYTES], Vec<u8>), CryptoError> {
        let mut buffer = plaintext.to_vec();
        let tag = self.seal_in_place(iv, &mut buffer)?;
        Ok((tag, buffer))
    }

    /// Authenticates and decrypts; a wrong tag, key or IV is an error.
    pub fn open(&self, iv: &[u8], tag: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut buffer = Vec::new();
        self.open_into(iv, tag, ciphertext, &mut buffer)?;
        Ok(buffer)
    }

    /// Authenticates and decrypts into `buffer`, replacing its contents, so that a caller can
    /// keep one buffer rather than allocate per message.
    pub fn open_into(
        &self,
        iv: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
        buffer: &mut Vec<u8>,
    ) -> Result<(), CryptoError> {
        if tag.len() != TAG_BYTES {
            return Err(CryptoError);
        }
        buffer.clear();
        buffer.extend_from_slice(ciphertext);
        match iv.len() {
            12 => {
                let iv: [u8; 12] = iv.try_into().map_err(|_| CryptoError)?;
                let tag: [u8; TAG_BYTES] = tag.try_into().map_err(|_| CryptoError)?;
                self.iv12
                    .open_in_place_separate_tag(
                        Nonce::assume_unique_for_key(iv),
                        Aad::empty(),
                        Tag::from(tag),
                        buffer,
                        0..,
                    )
                    .map_err(|_| CryptoError)?;
            }
            16 => {
                let tag = GenericArray::from_slice(tag);
                self.iv16
                    .decrypt_in_place_detached(GenericArray::from_slice(iv), b"", buffer, tag)
                    .map_err(|_| CryptoError)?;
            }
            _ => return Err(CryptoError),
        }
        Ok(())
    }
}

/// Who sealed a control message; part of the V2 IV so the two directions never share one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Client,
    Host,
}

/// An IV of 12 or 16 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Iv {
    bytes: [u8; 16],
    len: usize,
}

impl Iv {
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// The IV of control message `sequence`. With `SS_ENC_CONTROL_V2` it is 12 bytes: the
/// sequence little-endian, then `'C'` or `'H'` for the origin and `'C'` for the control
/// stream at bytes 10 and 11. Otherwise it is GFE's 16 bytes holding only the sequence's low
/// byte.
pub fn control_iv(sequence: u32, v2: bool, origin: Origin) -> Iv {
    let dir = match origin {
        Origin::Client => b'C',
        Origin::Host => b'H',
    };
    let (bytes, len) = rubylight_wire::packet::control_iv(sequence, v2, dir);
    Iv { bytes, len }
}

pub fn cbc_encrypt(
    key: &Key,
    iv: &[u8; 16],
    data: &[u8],
    padding: CbcPadding,
) -> Result<Vec<u8>, CryptoError> {
    rubylight_wire::crypto::cbc_encrypt(key, iv, data, padding).map_err(|_| CryptoError)
}

/// Decrypts and, with `pkcs7`, removes and checks PKCS#7 padding.
pub fn cbc_decrypt(
    key: &Key,
    iv: &[u8; 16],
    data: &[u8],
    pkcs7: bool,
) -> Result<Vec<u8>, CryptoError> {
    rubylight_wire::crypto::cbc_decrypt(key, iv, data, pkcs7).map_err(|_| CryptoError)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = *b"0123456789abcdef";

    #[test]
    fn control_ivs_follow_the_c() {
        let iv = control_iv(0x0403_0201, true, Origin::Client);
        assert_eq!(iv.as_slice(), &[1, 2, 3, 4, 0, 0, 0, 0, 0, 0, b'C', b'C']);
        let iv = control_iv(0x0403_0201, true, Origin::Host);
        assert_eq!(iv.as_slice()[10], b'H');
        let iv = control_iv(0x0403_0201, false, Origin::Client);
        assert_eq!(iv.as_slice().len(), 16);
        assert_eq!(iv.as_slice()[0], 1);
        assert!(iv.as_slice()[1..].iter().all(|&b| b == 0));
    }

    #[test]
    fn gcm_round_trips_with_both_iv_sizes_and_rejects_tampering() {
        let gcm = Gcm::new(&KEY);
        for iv_len in [12, 16] {
            let iv = vec![7; iv_len];
            let (tag, sealed) = gcm.seal(&iv, b"hello control").unwrap();
            assert_ne!(sealed, b"hello control");
            assert_eq!(gcm.open(&iv, &tag, &sealed).unwrap(), b"hello control");
            let mut bad = sealed.clone();
            bad[0] ^= 1;
            assert_eq!(gcm.open(&iv, &tag, &bad), Err(CryptoError));
            assert_eq!(gcm.open(&iv[..iv_len - 1], &tag, &sealed), Err(CryptoError));
        }
        assert_eq!(gcm.seal(&[0; 8], b"x"), Err(CryptoError));
    }

    #[test]
    fn gcm_matches_the_hosts_implementation() {
        let iv = control_iv(9, true, Origin::Client);
        let (tag, sealed) = Gcm::new(&KEY).seal(iv.as_slice(), b"interop").unwrap();
        let opened = rubylight_wire::crypto::gcm_open(&KEY, iv.as_slice(), &tag, &sealed).unwrap();
        assert_eq!(opened, b"interop");
        let (tag, sealed) = rubylight_wire::crypto::gcm_seal(&KEY, &[3; 16], b"legacy").unwrap();
        assert_eq!(
            Gcm::new(&KEY).open(&[3; 16], &tag, &sealed).unwrap(),
            b"legacy"
        );
    }

    #[test]
    fn cbc_paddings() {
        let iv = rikey_iv(0xffff_fffe, 3);
        assert_eq!(&iv[..4], &[0, 0, 0, 1]);
        assert!(iv[4..].iter().all(|&b| b == 0));

        let sealed = cbc_encrypt(&KEY, &iv, &[1; 16], CbcPadding::Pkcs7).unwrap();
        assert_eq!(sealed.len(), 32);
        assert_eq!(cbc_decrypt(&KEY, &iv, &sealed, true).unwrap(), [1; 16]);
        assert_eq!(
            rubylight_wire::crypto::cbc_open(&KEY, &iv, &sealed).unwrap(),
            [1; 16]
        );

        let sealed = cbc_encrypt(&KEY, &iv, &[1; 16], CbcPadding::None).unwrap();
        assert_eq!(sealed.len(), 16);
        assert_eq!(
            cbc_encrypt(&KEY, &iv, &[1; 15], CbcPadding::None),
            Err(CryptoError)
        );

        let sealed = cbc_encrypt(&KEY, &iv, &[9; 13], CbcPadding::BlockThenPkcs7).unwrap();
        assert_eq!(sealed.len(), 32);
        let opened = cbc_decrypt(&KEY, &iv, &sealed, true).unwrap();
        assert_eq!(&opened[..13], &[9; 13]);
        assert_eq!(&opened[13..], &[3, 3, 3]);
        assert_eq!(
            cbc_decrypt(&KEY, &iv, &sealed[..31], true),
            Err(CryptoError)
        );
    }

    #[test]
    fn chacha_matches_wires_implementation() {
        let key = [0x42u8; 32];
        let iv = [0x17u8; 12];
        let aad = b"header-binding";
        let plain = b"authenticated chacha20 payload";

        let ring_chacha = ChaCha::new(&key);
        let wire_chacha = rubylight_wire::aead_media::ChaChaKey::new(&key);

        let (tag, sealed) = ring_chacha.seal(&iv, aad, plain).unwrap();
        assert_eq!(wire_chacha.open(&iv, aad, &tag, &sealed).unwrap(), plain);

        let (wire_tag, wire_sealed) = wire_chacha.seal(&iv, aad, plain).unwrap();
        assert_eq!((wire_tag, wire_sealed.as_slice()), (tag, sealed.as_slice()));
        assert_eq!(
            ring_chacha.open(&iv, aad, &wire_tag, &wire_sealed).unwrap(),
            plain
        );

        let mut bad_tag = wire_tag;
        bad_tag[0] ^= 1;
        assert_eq!(
            ring_chacha.open(&iv, aad, &bad_tag, &wire_sealed),
            Err(CryptoError)
        );
    }
}
