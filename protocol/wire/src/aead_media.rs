//! ChaCha20-Poly1305 AEAD, directional TLS-exporter media keys, authenticated audio/mic
//! AEAD with sliding replay-window protection, and cipher negotiation policy.
//!
//! Adapted from Punktfunk (`crates/core/punktfunk-core/src/crypto.rs`,
//! `crates/core/punktfunk-core/src/session/replay.rs`,
//! `crates/core/punktfunk-core/src/quic/caps.rs`, and
//! `clients/android/native/src/session/connect.rs`, Copyright (c) 2026 unom - Enrico Bühler,
//! MIT License).
//!
//! Legacy Moonlight clients stay byte-exact on existing AES-128-GCM video/control and
//! AES-128-CBC audio/mic paths; ChaCha20-Poly1305 and authenticated AEAD audio/mic are
//! gated behind explicit capability negotiation.

use crate::crypto::{CbcKey, GcmKey};
use crate::mic;
use crate::packet::ControlCipher;
use crate::spake2::{hkdf_expand_sha256, hkdf_extract_sha256};
use anyhow::{Result, bail};
use ring::aead::{AES_128_GCM, Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, Tag, UnboundKey};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use zeroize::{Zeroize, Zeroizing};

pub const TAG_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;

/// RFC 9001 §6.6 key-update cadence for media packet sealing (2^23 packets per key index).
pub const MEDIA_KEY_PACKETS: u64 = 1 << 23;

/// Capability bit advertised by clients without fast hardware AES (e.g. ARMv7/TV devices).
pub const VIDEO_CAP_CHACHA20: u8 = 0x40;

/// Reserved `SessionCiphers` / `a=x-rl-cipher` bitmask constants (`00-protocol-reservations.md`).
pub const CIPHER_MASK_AES_128_GCM: u8 = 0x01;
pub const CIPHER_MASK_CHACHA20_POLY1305: u8 = 0x02;
pub const CIPHER_MASK_AEAD_AUDIO_MIC: u8 = 0x04;

/// Reserved HKDF info string for RTSP/launch `rikey`-derived 32-byte ChaCha20 session keys.
pub const CHACHA20_SESSION_KEY_INFO: &[u8] = b"rubylight chacha20-poly1305 v1";

/// Sliding replay window size for AEAD audio/mic streams (4096 packets: >20 s at 5 ms/pkt).
pub const AUDIO_REPLAY_WINDOW: u64 = 4096;

/// Sliding replay window size for high-rate video streams (131072 packets, Punktfunk default).
pub const MEDIA_REPLAY_WINDOW: u64 = 131_072;

/// AEAD header size for authenticated audio RTP packets (`[header(12)]`, bound as AAD).
pub const AUDIO_AEAD_HEADER_LEN: usize = 12;

/// AEAD header size for authenticated mic packets (`[mic_hdr(12) || roc_le(4)]`, bound as AAD).
pub const MIC_AEAD_HEADER_LEN: usize = 16;

/// Flag set in `datagram[0]` of AEAD-authenticated mic packets (legacy CBC leaves bit 0 clear).
pub const MIC_FLAG_AEAD: u8 = 0x01;

/// Derives the 32-byte ChaCha20-Poly1305 session key from Moonlight's `rikey` (IKM) and
/// big-endian `rikeyid` (salt) via RFC 5869 HKDF-SHA256.
pub fn derive_chacha20_session_key(rikey: &[u8; 16], rikey_id: u32) -> Zeroizing<[u8; 32]> {
    let mut prk = Zeroizing::new(hkdf_extract_sha256(&rikey_id.to_be_bytes(), rikey));
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf_expand_sha256(&prk, &[CHACHA20_SESSION_KEY_INFO], &mut *key);
    prk.zeroize();
    key
}

/// Computes the `SessionCiphers` / `a=x-rl-cipher` bitmask offered by a host.
pub const fn offered_cipher_mask(host_chacha20_enabled: bool, allow_aead_audio: bool) -> u8 {
    CIPHER_MASK_AES_128_GCM
        | if host_chacha20_enabled {
            CIPHER_MASK_CHACHA20_POLY1305
        } else {
            0
        }
        | if allow_aead_audio {
            CIPHER_MASK_AEAD_AUDIO_MIC
        } else {
            0
        }
}

/// Endpoint role in a directional key schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamRole {
    Host,
    Client,
}

/// Negotiable media/control AEAD suite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MediaSuite {
    #[default]
    Aes128Gcm,
    ChaCha20Poly1305,
}

impl MediaSuite {
    /// Wire identifier in capability negotiation.
    pub const fn wire_id(self) -> u8 {
        match self {
            Self::Aes128Gcm => 0,
            Self::ChaCha20Poly1305 => 1,
        }
    }

    /// `SessionCiphers` / `x-rl-cipher` mask bit (`1` = AES-128-GCM, `2` = ChaCha20-Poly1305).
    pub const fn cipher_mask_bit(self) -> u8 {
        match self {
            Self::Aes128Gcm => CIPHER_MASK_AES_128_GCM,
            Self::ChaCha20Poly1305 => CIPHER_MASK_CHACHA20_POLY1305,
        }
    }

    pub const fn from_cipher_mask_bit(bit: u8) -> Option<Self> {
        match bit {
            CIPHER_MASK_AES_128_GCM => Some(Self::Aes128Gcm),
            CIPHER_MASK_CHACHA20_POLY1305 => Some(Self::ChaCha20Poly1305),
            _ => None,
        }
    }

    pub const fn tag_len(self) -> usize {
        TAG_LEN
    }

    pub const fn nonce_len(self) -> usize {
        NONCE_LEN
    }
}

/// Session-level cipher policy separating legacy Moonlight clients from AEAD-capable clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionCipherPolicy {
    /// Stock Moonlight / legacy Nightjar: AES-128-GCM video/control and AES-128-CBC audio/mic.
    LegacyMoonlight,
    /// Negotiated Rubylight/Punktfunk AEAD across video, control, audio, and mic.
    AuthenticatedAead(MediaSuite),
}

/// Client-side hardware/platform inputs for pure cipher preference selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientCipherCaps {
    /// Client supports Rubylight AEAD negotiation & authenticated audio/mic.
    pub supports_aead_media: bool,
    /// Platform has hardware AES acceleration (AES-NI / ARMv8 crypto) and sufficient cores.
    pub has_fast_aes: bool,
    /// Platform is a 32-bit ARM / TV target without hardware AES where ChaCha20 outperforms GCM.
    pub is_low_aes_arm_tv: bool,
    /// Explicit override keeping AES-128-GCM even on software-AES targets.
    pub force_aes: bool,
}

impl ClientCipherCaps {
    /// Pure preference check: falls back to ChaCha20-Poly1305 when hardware AES is absent or
    /// on 32-bit ARM/TV targets lacking fast AES, unless `force_aes` is set.
    pub const fn prefer_chacha20(self) -> bool {
        !self.force_aes && (!self.has_fast_aes || self.is_low_aes_arm_tv)
    }

    /// Ordered preference list sent during capability negotiation. Empty for legacy clients.
    pub fn offered_suites(self) -> Vec<MediaSuite> {
        if !self.supports_aead_media {
            return Vec::new();
        }
        if self.prefer_chacha20() {
            vec![MediaSuite::ChaCha20Poly1305, MediaSuite::Aes128Gcm]
        } else {
            vec![MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305]
        }
    }

    /// Video capability flag byte (`VIDEO_CAP_CHACHA20` when AEAD + ChaCha20 preferred).
    pub const fn video_cap_bits(self) -> u8 {
        if self.supports_aead_media && self.prefer_chacha20() {
            VIDEO_CAP_CHACHA20
        } else {
            0
        }
    }
}

/// Host cipher policy configuration (`chacha20` toggle default ON, matching Punktfunk).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostCipherConfig {
    /// Host `chacha20` toggle (default `true`; disabling forces AES-128-GCM).
    pub chacha20_enabled: bool,
    /// Whether the host offers authenticated AEAD media to capable clients.
    pub allow_aead_media: bool,
}

impl Default for HostCipherConfig {
    fn default() -> Self {
        Self {
            chacha20_enabled: true,
            allow_aead_media: true,
        }
    }
}

/// Detects at compile/runtime whether the current build target should prefer ChaCha20 fallback.
///
/// ARMv7 Android defaults to ChaCha20; x86/x86_64/aarch64 check CPU AES instructions.
pub fn current_target_prefers_chacha20() -> bool {
    if cfg!(all(target_arch = "arm", target_os = "android")) {
        return true;
    }
    !cpu_has_aes()
}

#[cfg(target_arch = "aarch64")]
fn cpu_has_aes() -> bool {
    std::arch::is_aarch64_feature_detected!("aes")
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn cpu_has_aes() -> bool {
    std::arch::is_x86_feature_detected!("aes")
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86", target_arch = "x86_64")))]
fn cpu_has_aes() -> bool {
    false
}

/// Pure host-side cipher negotiation policy.
///
/// Legacy Moonlight clients (`!client_supports_aead`) or hosts with `allow_aead_media == false`
/// always stay on [`SessionCipherPolicy::LegacyMoonlight`]. Capable clients receive
/// `ChaCha20Poly1305` only when `host.chacha20_enabled` is true and the client requests it
/// (either as first preference in `client_offered_suites` or via `VIDEO_CAP_CHACHA20`).
pub fn negotiate_session_cipher(
    host: HostCipherConfig,
    client_supports_aead: bool,
    client_offered_suites: &[MediaSuite],
    client_wants_chacha20_bit: bool,
) -> SessionCipherPolicy {
    if !host.allow_aead_media || !client_supports_aead {
        return SessionCipherPolicy::LegacyMoonlight;
    }
    let client_prefers_chacha = client_offered_suites.first()
        == Some(&MediaSuite::ChaCha20Poly1305)
        || (client_offered_suites.is_empty() && client_wants_chacha20_bit);
    let suite = if host.chacha20_enabled && client_prefers_chacha {
        MediaSuite::ChaCha20Poly1305
    } else {
        MediaSuite::Aes128Gcm
    };
    SessionCipherPolicy::AuthenticatedAead(suite)
}

/// Pre-expanded ChaCha20-Poly1305 AEAD key (RFC 8439, 32-byte key, 12-byte nonce, 16-byte tag),
/// backed by `ring` for hardware/SIMD acceleration.
pub struct ChaChaKey(Box<LessSafeKey>);

impl ChaChaKey {
    pub fn new(key: &[u8; 32]) -> Self {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, key)
            .expect("32-byte key is always valid for ChaCha20-Poly1305");
        Self(Box::new(LessSafeKey::new(unbound)))
    }

    #[inline]
    pub fn seal_in_place(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        data: &mut [u8],
    ) -> Result<[u8; TAG_LEN]> {
        let tag = self
            .0
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(*nonce), Aad::from(aad), data)
            .map_err(|_| anyhow::anyhow!("ChaCha20-Poly1305 encryption failed"))?;
        let mut out = [0u8; TAG_LEN];
        out.copy_from_slice(tag.as_ref());
        Ok(out)
    }

    pub fn seal(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<([u8; TAG_LEN], Vec<u8>)> {
        let mut buf = plaintext.to_vec();
        let tag = self.seal_in_place(nonce, aad, &mut buf)?;
        Ok((tag, buf))
    }

    #[inline]
    pub fn open_in_place(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        tag: &[u8; TAG_LEN],
        data: &mut [u8],
    ) -> Result<()> {
        if self
            .0
            .open_in_place_separate_tag(
                Nonce::assume_unique_for_key(*nonce),
                Aad::from(aad),
                Tag::from(*tag),
                data,
                0..,
            )
            .is_err()
        {
            data.zeroize();
            bail!("ChaCha20-Poly1305 authentication failed");
        }
        Ok(())
    }

    pub fn open_into<'a>(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<&'a [u8]> {
        if tag.len() != TAG_LEN {
            out.clear();
            bail!("invalid authentication tag");
        }
        out.clear();
        out.extend_from_slice(ciphertext);
        let tag: [u8; TAG_LEN] = tag.try_into().unwrap();
        if self.open_in_place(nonce, aad, &tag, out).is_err() {
            out.clear();
            bail!("ChaCha20-Poly1305 authentication failed");
        }
        Ok(out.as_slice())
    }

    pub fn open(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(ciphertext.len());
        self.open_into(nonce, aad, tag, ciphertext, &mut out)?;
        Ok(out)
    }
}

/// Unified 12-byte-nonce AEAD cipher over AES-128-GCM and ChaCha20-Poly1305,
/// backed by `ring` for AES-NI / ARMv8 Crypto / SIMD acceleration.
pub enum AeadCipher {
    Aes128Gcm(Box<LessSafeKey>),
    ChaCha20Poly1305(ChaChaKey),
}

impl AeadCipher {
    pub fn aes128_gcm(key: &[u8; 16]) -> Self {
        let unbound = UnboundKey::new(&AES_128_GCM, key)
            .expect("16-byte key is always valid for AES-128-GCM");
        Self::Aes128Gcm(Box::new(LessSafeKey::new(unbound)))
    }

    pub fn chacha20_poly1305(key: &[u8; 32]) -> Self {
        Self::ChaCha20Poly1305(ChaChaKey::new(key))
    }

    /// Constructs the AEAD from `suite` and an appropriately sized key slice (16 or 32 bytes).
    pub fn new(suite: MediaSuite, key: &[u8]) -> Result<Self> {
        match suite {
            MediaSuite::Aes128Gcm => {
                let k: &[u8; 16] = key
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("AES-128-GCM requires a 16-byte key"))?;
                Ok(Self::aes128_gcm(k))
            }
            MediaSuite::ChaCha20Poly1305 => {
                let k: &[u8; 32] = key
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("ChaCha20-Poly1305 requires a 32-byte key"))?;
                Ok(Self::chacha20_poly1305(k))
            }
        }
    }

    pub const fn suite(&self) -> MediaSuite {
        match self {
            Self::Aes128Gcm(_) => MediaSuite::Aes128Gcm,
            Self::ChaCha20Poly1305(_) => MediaSuite::ChaCha20Poly1305,
        }
    }

    #[inline]
    pub fn seal_in_place(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        data: &mut [u8],
    ) -> Result<[u8; TAG_LEN]> {
        match self {
            Self::Aes128Gcm(gcm) => {
                let tag = gcm
                    .seal_in_place_separate_tag(
                        Nonce::assume_unique_for_key(*nonce),
                        Aad::from(aad),
                        data,
                    )
                    .map_err(|_| anyhow::anyhow!("AES-128-GCM encryption failed"))?;
                let mut out = [0u8; TAG_LEN];
                out.copy_from_slice(tag.as_ref());
                Ok(out)
            }
            Self::ChaCha20Poly1305(chacha) => chacha.seal_in_place(nonce, aad, data),
        }
    }

    #[inline]
    pub fn open_in_place(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        tag: &[u8; TAG_LEN],
        data: &mut [u8],
    ) -> Result<()> {
        match self {
            Self::Aes128Gcm(gcm) => {
                if gcm
                    .open_in_place_separate_tag(
                        Nonce::assume_unique_for_key(*nonce),
                        Aad::from(aad),
                        Tag::from(*tag),
                        data,
                        0..,
                    )
                    .is_err()
                {
                    data.zeroize();
                    bail!("AES-128-GCM authentication failed");
                }
                Ok(())
            }
            Self::ChaCha20Poly1305(chacha) => chacha.open_in_place(nonce, aad, tag, data),
        }
    }

    pub fn open_into<'a>(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<&'a [u8]> {
        if tag.len() != TAG_LEN {
            out.clear();
            bail!("invalid authentication tag");
        }
        out.clear();
        out.extend_from_slice(ciphertext);
        let tag: [u8; TAG_LEN] = tag.try_into().unwrap();
        if self.open_in_place(nonce, aad, &tag, out).is_err() {
            out.clear();
            bail!("AEAD authentication failed");
        }
        Ok(out.as_slice())
    }

    pub fn seal(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<([u8; TAG_LEN], Vec<u8>)> {
        let mut buf = plaintext.to_vec();
        let tag = self.seal_in_place(nonce, aad, &mut buf)?;
        Ok((tag, buf))
    }

    pub fn open(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        tag: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(ciphertext.len());
        self.open_into(nonce, aad, tag, ciphertext, &mut out)?;
        Ok(out)
    }
}

/// Directional media secrets derived from a TLS exporter secret or session key.
#[derive(Clone)]
pub struct MediaKeys {
    pub suite: MediaSuite,
    pub host_to_client: [u8; 32],
    pub client_to_host: [u8; 32],
}

impl MediaKeys {
    /// Derives independent directional secrets from a 32-byte TLS exporter output.
    pub fn derive(exporter: &[u8; 32], suite: MediaSuite) -> Self {
        let mut keys = Self {
            suite,
            host_to_client: [0; 32],
            client_to_host: [0; 32],
        };
        hkdf_expand_sha256(exporter, &[b"rl media h2c"], &mut keys.host_to_client);
        hkdf_expand_sha256(exporter, &[b"rl media c2h"], &mut keys.client_to_host);
        keys
    }
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        self.host_to_client.zeroize();
        self.client_to_host.zeroize();
    }
}

impl std::fmt::Debug for MediaKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MediaKeys({:?}, <redacted>)", self.suite)
    }
}

/// `iv XOR (0u32 || seq_be)`, matching QUIC / Punktfunk per-packet nonce construction.
pub fn media_nonce(iv: &[u8; NONCE_LEN], seq: u64) -> [u8; NONCE_LEN] {
    let mut n = *iv;
    for (b, s) in n[4..].iter_mut().zip(seq.to_be_bytes()) {
        *b ^= s;
    }
    n
}

struct PacketKey {
    cipher: AeadCipher,
    iv: [u8; NONCE_LEN],
}

impl PacketKey {
    fn seal(&self, seq: u64, aad: &[u8], buf: &mut [u8]) -> Result<()> {
        let split = buf
            .len()
            .checked_sub(TAG_LEN)
            .ok_or_else(|| anyhow::anyhow!("packet buffer smaller than tag"))?;
        let (plaintext, tag_slot) = buf.split_at_mut(split);
        let tag = self
            .cipher
            .seal_in_place(&media_nonce(&self.iv, seq), aad, plaintext)?;
        tag_slot.copy_from_slice(&tag);
        Ok(())
    }
}

struct MediaDir {
    suite: MediaSuite,
    secret: [u8; 32],
    keys: Mutex<VecDeque<(u64, Arc<PacketKey>)>>,
}

impl MediaDir {
    fn new(suite: MediaSuite, secret: [u8; 32]) -> Self {
        Self {
            suite,
            secret,
            keys: Mutex::new(VecDeque::with_capacity(3)),
        }
    }

    fn key(&self, seq: u64) -> Arc<PacketKey> {
        let index = seq / MEDIA_KEY_PACKETS;
        let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, k)) = keys.iter().find(|(i, _)| *i == index) {
            return Arc::clone(k);
        }
        let n = index.to_be_bytes();
        let mut iv = [0u8; NONCE_LEN];
        hkdf_expand_sha256(&self.secret, &[b"rl iv", &n], &mut iv);
        let cipher = match self.suite {
            MediaSuite::Aes128Gcm => {
                let mut k = Zeroizing::new([0u8; 16]);
                hkdf_expand_sha256(&self.secret, &[b"rl key", &n], &mut *k);
                AeadCipher::aes128_gcm(&k)
            }
            MediaSuite::ChaCha20Poly1305 => {
                let mut k = Zeroizing::new([0u8; 32]);
                hkdf_expand_sha256(&self.secret, &[b"rl key", &n], &mut *k);
                AeadCipher::chacha20_poly1305(&k)
            }
        };
        let key = Arc::new(PacketKey { cipher, iv });
        if keys.len() == 3 {
            keys.pop_front();
        }
        keys.push_back((index, Arc::clone(&key)));
        key
    }
}

impl Drop for MediaDir {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

/// Directional rotating-key media AEAD (AES-128-GCM or ChaCha20-Poly1305) keyed by [`MediaKeys`].
pub struct MediaSessionCrypto {
    send: MediaDir,
    recv: MediaDir,
    clear_len: usize,
}

impl MediaSessionCrypto {
    pub fn new(keys: &MediaKeys, role: StreamRole, clear_len: usize) -> Self {
        let (send, recv) = match role {
            StreamRole::Host => (keys.host_to_client, keys.client_to_host),
            StreamRole::Client => (keys.client_to_host, keys.host_to_client),
        };
        Self {
            send: MediaDir::new(keys.suite, send),
            recv: MediaDir::new(keys.suite, recv),
            clear_len,
        }
    }

    pub const fn clear_len(&self) -> usize {
        self.clear_len
    }

    /// Seals `wire` (`clear_prefix || plaintext || TAG_LEN_scratch`) in place for packet `seq`.
    pub fn seal_wire(&self, seq: u64, wire: &mut [u8]) -> Result<()> {
        let at = self.clear_len.min(wire.len());
        let (aad, rest) = wire.split_at_mut(at);
        self.send.key(seq).seal(seq, aad, rest)
    }

    /// Opens `wire` (`clear_prefix || ciphertext || tag`) in place, returning the total packet
    /// length including `clear_prefix`.
    pub fn open_wire(&self, seq: u64, wire: &mut [u8]) -> Result<usize> {
        let at = self.clear_len.min(wire.len());
        let (aad, rest) = wire.split_at_mut(at);
        Ok(at + self.open_media(seq, aad, rest)?)
    }

    /// Opens `buf` (`ciphertext || tag`) in place with explicit `aad`, returning plaintext length.
    pub fn open_media(&self, seq: u64, aad: &[u8], buf: &mut [u8]) -> Result<usize> {
        if buf.len() < TAG_LEN {
            bail!("packet shorter than authentication tag");
        }
        let key = self.recv.key(seq);
        let split = buf.len() - TAG_LEN;
        let (ciphertext, tag_slice) = buf.split_at_mut(split);
        let tag: [u8; TAG_LEN] = (&*tag_slice).try_into().unwrap();
        key.cipher
            .open_in_place(&media_nonce(&key.iv, seq), aad, &tag, ciphertext)?;
        Ok(split)
    }
}

/// Sliding-window anti-replay over AEAD-authenticated 64-bit packet sequences.
///
/// Adapted from Punktfunk (`crates/core/punktfunk-core/src/session/replay.rs`).
/// Call [`Self::would_accept`] before decrypting and [`Self::accept`] ONLY after AEAD
/// verification succeeds so forged datagrams cannot advance or poison the window.
#[derive(Clone, Debug)]
pub struct SlidingReplayWindow {
    window_bits: u64,
    highest: u64,
    seen: bool,
    bits: Box<[u64]>,
}

impl SlidingReplayWindow {
    pub fn new(window_bits: u64) -> Self {
        assert!(
            window_bits >= 64 && window_bits.is_multiple_of(64),
            "replay window size must be a positive multiple of 64"
        );
        let words = (window_bits / 64) as usize;
        Self {
            window_bits,
            highest: 0,
            seen: false,
            bits: vec![0u64; words].into_boxed_slice(),
        }
    }

    pub fn audio() -> Self {
        Self::new(AUDIO_REPLAY_WINDOW)
    }

    pub fn media() -> Self {
        Self::new(MEDIA_REPLAY_WINDOW)
    }

    pub fn highest(&self) -> Option<u64> {
        self.seen.then_some(self.highest)
    }

    #[inline]
    fn word_bit(&self, seq: u64) -> (usize, u64) {
        let idx = (seq % self.window_bits) as usize;
        (idx / 64, 1u64 << (idx % 64))
    }

    fn is_set(&self, seq: u64) -> bool {
        let (w, b) = self.word_bit(seq);
        self.bits[w] & b != 0
    }

    fn set(&mut self, seq: u64) {
        let (w, b) = self.word_bit(seq);
        self.bits[w] |= b;
    }

    fn clear_range(&mut self, from: u64, to: u64) {
        let mut s = from;
        while s < to {
            let bit = (s % 64) as u32;
            let run = (64 - u64::from(bit)).min(to - s);
            let mask = if run == 64 {
                u64::MAX
            } else {
                ((1u64 << run) - 1) << bit
            };
            let (w, _) = self.word_bit(s);
            self.bits[w] &= !mask;
            s += run;
        }
    }

    /// Cheap pre-authentication check: true if `seq` is inside the window and at most one
    /// media-key rotation epoch ahead of the current high-water mark.
    pub fn plausible(&self, seq: u64) -> bool {
        let reference = self.highest().unwrap_or(0);
        seq / MEDIA_KEY_PACKETS <= reference / MEDIA_KEY_PACKETS + 1
            && reference.saturating_sub(seq) < self.window_bits
    }

    /// Pure check returning whether `seq` would be accepted without mutating state.
    pub fn would_accept(&self, seq: u64) -> bool {
        if !self.seen {
            return true;
        }
        if seq > self.highest {
            return true;
        }
        self.highest - seq < self.window_bits && !self.is_set(seq)
    }

    /// Records `seq` as accepted if it is unseen and within the sliding window.
    pub fn accept(&mut self, seq: u64) -> bool {
        if !self.seen {
            self.seen = true;
            self.highest = seq;
            self.set(seq);
            return true;
        }
        if seq > self.highest {
            if seq - self.highest >= self.window_bits {
                self.bits.fill(0);
            } else {
                self.clear_range(self.highest + 1, seq);
            }
            self.highest = seq;
            self.set(seq);
            true
        } else if self.highest - seq >= self.window_bits || self.is_set(seq) {
            false
        } else {
            self.set(seq);
            true
        }
    }
}

/// Expands a wrapping 16-bit RTP sequence around `highest`, returning `None` on negative underflow.
pub fn expand_u16_seq(highest: Option<u64>, seq16: u16) -> Option<u64> {
    let Some(hi) = highest else {
        return Some(u64::from(seq16));
    };
    let delta = i64::from(seq16.wrapping_sub(hi as u16) as i16);
    u64::try_from(i128::from(hi) + i128::from(delta)).ok()
}

/// Video datagram AEAD cipher supporting legacy Moonlight AES-128-GCM and ChaCha20-Poly1305.
pub enum VideoPacketCipher {
    /// Legacy Moonlight `SS_ENC_VIDEO`: 16-byte `rikey`, empty AAD, 32-byte envelope.
    LegacyAes128Gcm(AeadCipher),
    /// Authenticated ChaCha20-Poly1305: 32-byte key, `[iv(12) || frame_le(4)]` AAD.
    ChaCha20Poly1305(ChaChaKey),
}

impl VideoPacketCipher {
    pub fn legacy_aes128_gcm(rikey: &[u8; 16]) -> Self {
        Self::LegacyAes128Gcm(AeadCipher::aes128_gcm(rikey))
    }

    pub fn chacha20_poly1305(key: &[u8; 32]) -> Self {
        Self::ChaCha20Poly1305(ChaChaKey::new(key))
    }

    /// Constructs the video cipher for `policy` from `rikey` (and optional `exporter_secret`).
    pub fn for_policy(
        policy: SessionCipherPolicy,
        rikey: &[u8; 16],
        exporter_secret: Option<&[u8; 32]>,
    ) -> Self {
        Self::for_policy_with_key_id(policy, rikey, 0, exporter_secret)
    }

    /// Constructs the video cipher using `derive_chacha20_session_key(rikey, rikey_id)` when
    /// no TLS exporter secret is supplied (`00-protocol-reservations.md`).
    pub fn for_policy_with_key_id(
        policy: SessionCipherPolicy,
        rikey: &[u8; 16],
        rikey_id: u32,
        exporter_secret: Option<&[u8; 32]>,
    ) -> Self {
        match policy {
            SessionCipherPolicy::LegacyMoonlight
            | SessionCipherPolicy::AuthenticatedAead(MediaSuite::Aes128Gcm) => {
                Self::legacy_aes128_gcm(rikey)
            }
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::ChaCha20Poly1305) => {
                let key = if let Some(exp) = exporter_secret {
                    let mut out = Zeroizing::new([0u8; 32]);
                    hkdf_expand_sha256(exp, &[b"rl video chacha20-v1"], &mut *out);
                    out
                } else {
                    derive_chacha20_session_key(rikey, rikey_id)
                };
                Self::chacha20_poly1305(&key)
            }
        }
    }

    /// Builds the 12-byte video packet nonce (`counter_le(8) || 0, 0, 0, 'V'`).
    pub fn video_nonce(counter: u64) -> [u8; NONCE_LEN] {
        let mut nonce = [0u8; NONCE_LEN];
        nonce[..8].copy_from_slice(&counter.to_le_bytes());
        nonce[11] = b'V';
        nonce
    }

    /// Seals `plaintext` into a 32-byte header `[nonce(12) || frame_le(4) || tag(16)]` + ciphertext.
    pub fn seal_datagram(
        &self,
        counter: u64,
        frame: u32,
        plaintext: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let nonce = Self::video_nonce(counter);
        out.clear();
        out.reserve(32 + plaintext.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&frame.to_le_bytes());
        out.extend_from_slice(&[0u8; TAG_LEN]);
        out.extend_from_slice(plaintext);
        let tag = match self {
            Self::LegacyAes128Gcm(aead) => aead.seal_in_place(&nonce, &[], &mut out[32..])?,
            Self::ChaCha20Poly1305(chacha) => {
                let (head, body) = out.split_at_mut(32);
                chacha.seal_in_place(&nonce, &head[..16], body)?
            }
        };
        out[16..32].copy_from_slice(&tag);
        Ok(())
    }

    /// Opens a video datagram into `out`, returning `(frame_index, plaintext_slice)`.
    pub fn open_datagram<'a>(
        &self,
        datagram: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<(u32, &'a [u8])> {
        if datagram.len() < 32 {
            out.clear();
            bail!("short encrypted video datagram");
        }
        let nonce: [u8; NONCE_LEN] = datagram[..12].try_into().unwrap();
        let frame = u32::from_le_bytes(datagram[12..16].try_into().unwrap());
        let tag = &datagram[16..32];
        let ct = &datagram[32..];
        let plain = match self {
            Self::LegacyAes128Gcm(aead) => aead.open_into(&nonce, &[], tag, ct, out)?,
            Self::ChaCha20Poly1305(chacha) => {
                chacha.open_into(&nonce, &datagram[..16], tag, ct, out)?
            }
        };
        Ok((frame, plain))
    }
}

/// Control-stream AEAD cipher supporting legacy Moonlight AES-128-GCM and ChaCha20-Poly1305.
pub enum ControlAeadCipher {
    LegacyAes128Gcm { gcm: Box<GcmKey>, v2: bool },
    ChaCha20Poly1305 { chacha: ChaChaKey },
}

impl ControlAeadCipher {
    pub fn legacy_aes128_gcm(rikey: &[u8; 16], v2: bool) -> Self {
        Self::LegacyAes128Gcm {
            gcm: Box::new(GcmKey::sized(rikey, !v2)),
            v2,
        }
    }

    pub fn chacha20_poly1305(key: &[u8; 32]) -> Self {
        Self::ChaCha20Poly1305 {
            chacha: ChaChaKey::new(key),
        }
    }

    /// Constructs the control cipher for `policy` from `rikey` (and optional `exporter_secret`).
    pub fn for_policy(
        policy: SessionCipherPolicy,
        rikey: &[u8; 16],
        v2: bool,
        exporter_secret: Option<&[u8; 32]>,
    ) -> Self {
        Self::for_policy_with_key_id(policy, rikey, 0, v2, exporter_secret)
    }

    /// Constructs the control cipher using `derive_chacha20_session_key(rikey, rikey_id)` when
    /// no TLS exporter secret is supplied (`00-protocol-reservations.md`).
    pub fn for_policy_with_key_id(
        policy: SessionCipherPolicy,
        rikey: &[u8; 16],
        rikey_id: u32,
        v2: bool,
        exporter_secret: Option<&[u8; 32]>,
    ) -> Self {
        match policy {
            SessionCipherPolicy::LegacyMoonlight
            | SessionCipherPolicy::AuthenticatedAead(MediaSuite::Aes128Gcm) => {
                Self::legacy_aes128_gcm(rikey, v2)
            }
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::ChaCha20Poly1305) => {
                let key = if let Some(exp) = exporter_secret {
                    let mut out = Zeroizing::new([0u8; 32]);
                    hkdf_expand_sha256(exp, &[b"rl control chacha20-v1"], &mut *out);
                    out
                } else {
                    derive_chacha20_session_key(rikey, rikey_id)
                };
                Self::chacha20_poly1305(&key)
            }
        }
    }

    fn v2_iv(seq: u32, origin: StreamRole) -> [u8; NONCE_LEN] {
        let mut iv = [0u8; NONCE_LEN];
        iv[..4].copy_from_slice(&seq.to_le_bytes());
        iv[10] = match origin {
            StreamRole::Host => b'H',
            StreamRole::Client => b'C',
        };
        iv[11] = b'C';
        iv
    }

    /// Seals one control message `(seq, kind, payload)` from `origin` in Moonlight's 0x0001
    /// encrypted control envelope.
    pub fn seal(&self, origin: StreamRole, seq: u32, kind: u16, payload: &[u8]) -> Result<Vec<u8>> {
        if payload.len() > u16::MAX as usize - 24 {
            bail!("control packet too large");
        }
        let mut out = Vec::with_capacity(28 + payload.len());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&((24 + payload.len()) as u16).to_le_bytes());
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&[0u8; TAG_LEN]);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(payload);

        let tag = match self {
            Self::LegacyAes128Gcm { gcm, v2 } => {
                if *v2 {
                    let iv = Self::v2_iv(seq, origin);
                    gcm.seal_in_place(&iv, &mut out[24..])?
                } else {
                    let mut iv = [0u8; 16];
                    iv[0] = seq as u8;
                    gcm.seal_in_place(&iv, &mut out[24..])?
                }
            }
            Self::ChaCha20Poly1305 { chacha } => {
                let iv = Self::v2_iv(seq, origin);
                chacha.seal_in_place(&iv, &[], &mut out[24..])?
            }
        };
        out[8..24].copy_from_slice(&tag);
        Ok(out)
    }

    /// Opens an encrypted control packet sent by `peer_origin` into `scratch`.
    pub fn open_into<'a>(
        &self,
        peer_origin: StreamRole,
        packet: &[u8],
        scratch: &'a mut Vec<u8>,
    ) -> Result<(u32, u16, &'a [u8])> {
        if packet.len() < 28 || u16::from_le_bytes(packet[..2].try_into().unwrap()) != 1 {
            scratch.clear();
            bail!("short encrypted control packet");
        }
        let len = u16::from_le_bytes(packet[2..4].try_into().unwrap()) as usize;
        if len + 4 != packet.len() {
            scratch.clear();
            bail!("control length mismatch");
        }
        let seq = u32::from_le_bytes(packet[4..8].try_into().unwrap());
        let tag = &packet[8..24];
        let sealed = &packet[24..];
        if sealed.len() < 4 {
            scratch.clear();
            bail!("short decrypted control header");
        }
        let _ = match self {
            Self::LegacyAes128Gcm { gcm, v2 } => {
                if *v2 {
                    let iv = Self::v2_iv(seq, peer_origin);
                    gcm.open_into(&iv, tag, sealed, scratch)?
                } else {
                    let mut iv = [0u8; 16];
                    iv[0] = seq as u8;
                    gcm.open_into(&iv, tag, sealed, scratch)?
                }
            }
            Self::ChaCha20Poly1305 { chacha } => {
                let iv = Self::v2_iv(seq, peer_origin);
                chacha.open_into(&iv, &[], tag, sealed, scratch)?
            }
        };
        if scratch.len() < 4 {
            scratch.clear();
            bail!("short decrypted control header");
        }
        let kind = u16::from_le_bytes(scratch[..2].try_into().unwrap());
        if u16::from_le_bytes(scratch[2..4].try_into().unwrap()) as usize != scratch.len() - 4 {
            scratch.clear();
            bail!("decrypted control length mismatch");
        }
        Ok((seq, kind, &scratch[4..]))
    }

    pub fn open(&self, peer_origin: StreamRole, packet: &[u8]) -> Result<(u32, u16, Vec<u8>)> {
        let mut scratch = Vec::with_capacity(packet.len().saturating_sub(24));
        let (seq, kind, _) = self.open_into(peer_origin, packet, &mut scratch)?;
        scratch.drain(..4);
        Ok((seq, kind, scratch))
    }
}

/// Backwards-compatible wrapper exposing legacy `ControlCipher` alongside `ControlAeadCipher`.
pub fn legacy_control_cipher(rikey: &[u8; 16], v2: bool) -> ControlCipher {
    ControlCipher::new(rikey, v2)
}

/// Derives a domain-separated stream AEAD cipher (audio vs mic) so streams sharing a root
/// secret never share a `(key, nonce)` pair.
fn derive_stream_aead(
    suite: MediaSuite,
    root_secret: &[u8],
    key_id: u32,
    domain: &[u8],
) -> AeadCipher {
    let mut prk = Zeroizing::new([0u8; 32]);
    let take = root_secret.len().min(32);
    prk[..take].copy_from_slice(&root_secret[..take]);
    let id_bytes = key_id.to_be_bytes();
    match suite {
        MediaSuite::Aes128Gcm => {
            let mut k = Zeroizing::new([0u8; 16]);
            hkdf_expand_sha256(&prk, &[domain, &id_bytes], &mut *k);
            AeadCipher::aes128_gcm(&k)
        }
        MediaSuite::ChaCha20Poly1305 => {
            let mut k = Zeroizing::new([0u8; 32]);
            hkdf_expand_sha256(&prk, &[domain, &id_bytes], &mut *k);
            AeadCipher::chacha20_poly1305(&k)
        }
    }
}

#[inline]
fn stream_nonce(key_id: u32, seq64: u64) -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    nonce[..4].copy_from_slice(&key_id.to_be_bytes());
    nonce[4..].copy_from_slice(&seq64.to_be_bytes());
    nonce
}

/// Authenticated AEAD sealer for audio RTP packets.
///
/// Wire format: `[0x80, pt, seq16_be(2), ts_be(4), roc_be(4)] || ciphertext || tag(16)` where
/// the 12-byte RTP header is authenticated as AAD and `seq64 = (roc << 16) | seq16` avoids
/// 16-bit nonce wraparound.
pub struct AudioAeadSealer {
    cipher: AeadCipher,
    key_id: u32,
    next_seq: u64,
}

impl AudioAeadSealer {
    pub fn new(suite: MediaSuite, root_secret: &[u8], key_id: u32) -> Self {
        Self {
            cipher: derive_stream_aead(suite, root_secret, key_id, b"rl-audio-aead-v1"),
            key_id,
            next_seq: 0,
        }
    }

    pub const fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Seals one audio payload at `next_seq`, writing the full RTP datagram into `out` and
    /// returning the assigned 64-bit sequence number.
    pub fn seal_rtp(
        &mut self,
        payload_type: u8,
        timestamp: u32,
        payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<u64> {
        let seq = self.next_seq;
        if seq >= (1u64 << 48) {
            bail!("audio AEAD sequence space exhausted");
        }
        let seq16 = seq as u16;
        let roc = (seq >> 16) as u32;
        out.clear();
        out.reserve(AUDIO_AEAD_HEADER_LEN + payload.len() + TAG_LEN);
        out.push(0x80);
        out.push(payload_type);
        out.extend_from_slice(&seq16.to_be_bytes());
        out.extend_from_slice(&timestamp.to_be_bytes());
        out.extend_from_slice(&roc.to_be_bytes());
        out.extend_from_slice(payload);
        let nonce = stream_nonce(self.key_id, seq);
        let (aad, body) = out.split_at_mut(AUDIO_AEAD_HEADER_LEN);
        let tag = self.cipher.seal_in_place(&nonce, aad, body)?;
        out.extend_from_slice(&tag);
        self.next_seq = seq + 1;
        Ok(seq)
    }
}

/// Authenticated AEAD opener for audio RTP packets with sliding replay-window protection.
pub struct AudioAeadOpener {
    cipher: AeadCipher,
    key_id: u32,
    replay: SlidingReplayWindow,
}

impl AudioAeadOpener {
    pub fn new(suite: MediaSuite, root_secret: &[u8], key_id: u32) -> Self {
        Self {
            cipher: derive_stream_aead(suite, root_secret, key_id, b"rl-audio-aead-v1"),
            key_id,
            replay: SlidingReplayWindow::audio(),
        }
    }

    pub fn replay_window(&self) -> &SlidingReplayWindow {
        &self.replay
    }

    /// Read-only cryptographic verification of an AEAD audio RTP datagram: checks version,
    /// replay window, AEAD tag and non-empty plaintext without advancing the replay window.
    pub fn verify_rtp(&self, datagram: &[u8]) -> bool {
        if datagram.len() < AUDIO_AEAD_HEADER_LEN + TAG_LEN || datagram[0] != 0x80 {
            return false;
        }
        let seq16 = u16::from_be_bytes([datagram[2], datagram[3]]);
        let roc = u32::from_be_bytes(datagram[8..12].try_into().unwrap());
        let seq64 = (u64::from(roc) << 16) | u64::from(seq16);
        if !self.replay.would_accept(seq64) {
            return false;
        }
        let aad = &datagram[..AUDIO_AEAD_HEADER_LEN];
        let body = &datagram[AUDIO_AEAD_HEADER_LEN..];
        let split = body.len() - TAG_LEN;
        let (ct, tag) = body.split_at(split);
        let nonce = stream_nonce(self.key_id, seq64);
        let mut scratch = Vec::with_capacity(ct.len());
        self.cipher
            .open_into(&nonce, aad, tag, ct, &mut scratch)
            .is_ok_and(|plain| !plain.is_empty())
    }

    /// Authenticates, anti-replay checks, and decrypts an AEAD audio RTP datagram into `out`,
    /// returning `(seq64, timestamp, plaintext)`.
    pub fn open_rtp<'a>(
        &mut self,
        datagram: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<(u64, u32, &'a [u8])> {
        if datagram.len() < AUDIO_AEAD_HEADER_LEN + TAG_LEN {
            out.clear();
            bail!("short AEAD audio packet");
        }
        if datagram[0] != 0x80 {
            out.clear();
            bail!("invalid RTP version byte");
        }
        let seq16 = u16::from_be_bytes([datagram[2], datagram[3]]);
        let timestamp = u32::from_be_bytes(datagram[4..8].try_into().unwrap());
        let roc = u32::from_be_bytes(datagram[8..12].try_into().unwrap());
        let seq64 = (u64::from(roc) << 16) | u64::from(seq16);
        if !self.replay.would_accept(seq64) {
            out.clear();
            bail!("replayed or stale audio packet seq {seq64}");
        }
        let aad = &datagram[..AUDIO_AEAD_HEADER_LEN];
        let body = &datagram[AUDIO_AEAD_HEADER_LEN..];
        let split = body.len() - TAG_LEN;
        let (ct, tag) = body.split_at(split);
        let nonce = stream_nonce(self.key_id, seq64);
        let plain = self.cipher.open_into(&nonce, aad, tag, ct, out)?;
        let accepted = self.replay.accept(seq64);
        debug_assert!(accepted);
        Ok((seq64, timestamp, plain))
    }
}

/// Gated audio packet crypto preserving legacy Moonlight AES-128-CBC when AEAD is not negotiated.
pub enum AudioPacketCrypto {
    Plain {
        seq: u16,
    },
    LegacyCbc {
        cbc: Box<CbcKey>,
        key_id: u32,
        seq: u16,
    },
    Aead {
        sealer: Box<AudioAeadSealer>,
        opener: Box<AudioAeadOpener>,
    },
}

impl AudioPacketCrypto {
    /// Builds the audio crypto mode gated by `policy`: legacy Moonlight keeps AES-128-CBC;
    /// AEAD-capable sessions get AES-128-GCM or ChaCha20-Poly1305 with replay protection.
    pub fn from_policy(
        policy: SessionCipherPolicy,
        encrypted: bool,
        rikey: &[u8; 16],
        key_id: u32,
        exporter_secret: Option<&[u8; 32]>,
    ) -> Self {
        if !encrypted {
            return Self::Plain { seq: 0 };
        }
        match policy {
            SessionCipherPolicy::LegacyMoonlight => Self::LegacyCbc {
                cbc: Box::new(CbcKey::new(rikey)),
                key_id,
                seq: 0,
            },
            SessionCipherPolicy::AuthenticatedAead(suite) => {
                let root: &[u8] = exporter_secret.map_or(&rikey[..], |e| &e[..]);
                Self::Aead {
                    sealer: Box::new(AudioAeadSealer::new(suite, root, key_id)),
                    opener: Box::new(AudioAeadOpener::new(suite, root, key_id)),
                }
            }
        }
    }

    pub const fn is_aead(&self) -> bool {
        matches!(self, Self::Aead { .. })
    }

    /// Seals an audio RTP packet using the negotiated mode.
    pub fn seal_rtp(&mut self, timestamp: u32, payload: &[u8], out: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::Plain { seq } => {
                out.clear();
                out.extend_from_slice(&[0x80, 97]);
                out.extend_from_slice(&seq.to_be_bytes());
                out.extend_from_slice(&timestamp.to_be_bytes());
                out.extend_from_slice(&0u32.to_be_bytes());
                out.extend_from_slice(payload);
                *seq = seq.wrapping_add(1);
                Ok(())
            }
            Self::LegacyCbc { cbc, key_id, seq } => {
                let iv = mic::iv(*key_id, *seq);
                out.clear();
                out.extend_from_slice(&[0x80, 97]);
                out.extend_from_slice(&seq.to_be_bytes());
                out.extend_from_slice(&timestamp.to_be_bytes());
                out.extend_from_slice(&0u32.to_be_bytes());
                cbc.seal_append(&iv, payload, out);
                *seq = seq.wrapping_add(1);
                Ok(())
            }
            Self::Aead { sealer, .. } => {
                sealer.seal_rtp(97, timestamp, payload, out)?;
                Ok(())
            }
        }
    }

    /// Opens an audio RTP packet using the negotiated mode.
    pub fn open_rtp<'a>(&mut self, datagram: &[u8], out: &'a mut Vec<u8>) -> Result<&'a [u8]> {
        if datagram.len() < 12 {
            out.clear();
            bail!("short RTP audio packet");
        }
        match self {
            Self::Plain { .. } => {
                out.clear();
                out.extend_from_slice(&datagram[12..]);
                Ok(out.as_slice())
            }
            Self::LegacyCbc { cbc, key_id, .. } => {
                let seq = u16::from_be_bytes([datagram[2], datagram[3]]);
                let iv = mic::iv(*key_id, seq);
                cbc.open_into(&iv, &datagram[12..], out)
            }
            Self::Aead { opener, .. } => {
                let (_, _, plain) = opener.open_rtp(datagram, out)?;
                Ok(plain)
            }
        }
    }
}

/// Authenticated AEAD sealer for microphone packets.
///
/// Wire format: `[flags(0x01), 0x61, seq16_le(2), ts_le(4), MAGIC_le(4), roc_le(4)] ||
/// ciphertext || tag(16)`. The 16-byte header is authenticated as AAD.
pub struct MicAeadSealer {
    cipher: AeadCipher,
    key_id: u32,
    next_seq: u64,
}

impl MicAeadSealer {
    pub fn new(suite: MediaSuite, root_secret: &[u8], key_id: u32) -> Self {
        Self {
            cipher: derive_stream_aead(suite, root_secret, key_id, b"rl-mic-aead-v1"),
            key_id,
            next_seq: 0,
        }
    }

    pub const fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn seal_opus(&mut self, timestamp: u32, opus: &[u8], out: &mut Vec<u8>) -> Result<u64> {
        let seq = self.next_seq;
        if seq >= (1u64 << 48) {
            bail!("mic AEAD sequence space exhausted");
        }
        let seq16 = seq as u16;
        let roc = (seq >> 16) as u32;
        out.clear();
        out.reserve(MIC_AEAD_HEADER_LEN + opus.len() + TAG_LEN);
        out.push(MIC_FLAG_AEAD);
        out.push(mic::PACKET_TYPE_OPUS);
        out.extend_from_slice(&seq16.to_le_bytes());
        out.extend_from_slice(&timestamp.to_le_bytes());
        out.extend_from_slice(&mic::MAGIC.to_le_bytes());
        out.extend_from_slice(&roc.to_le_bytes());
        out.extend_from_slice(opus);
        let nonce = stream_nonce(self.key_id, seq);
        let (aad, body) = out.split_at_mut(MIC_AEAD_HEADER_LEN);
        let tag = self.cipher.seal_in_place(&nonce, aad, body)?;
        out.extend_from_slice(&tag);
        self.next_seq = seq + 1;
        Ok(seq)
    }
}

/// Authenticated AEAD opener for microphone packets with sliding replay-window protection.
pub struct MicAeadOpener {
    cipher: AeadCipher,
    key_id: u32,
    replay: SlidingReplayWindow,
}

impl MicAeadOpener {
    pub fn new(suite: MediaSuite, root_secret: &[u8], key_id: u32) -> Self {
        Self {
            cipher: derive_stream_aead(suite, root_secret, key_id, b"rl-mic-aead-v1"),
            key_id,
            replay: SlidingReplayWindow::audio(),
        }
    }

    pub fn replay_window(&self) -> &SlidingReplayWindow {
        &self.replay
    }

    pub fn open_opus<'a>(
        &mut self,
        datagram: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<(u64, u32, &'a [u8])> {
        if datagram.len() <= MIC_AEAD_HEADER_LEN + TAG_LEN {
            out.clear();
            bail!("short AEAD mic packet");
        }
        if datagram[0] & MIC_FLAG_AEAD == 0
            || datagram[1] != mic::PACKET_TYPE_OPUS
            || u32::from_le_bytes(datagram[8..12].try_into().unwrap()) != mic::MAGIC
        {
            out.clear();
            bail!("invalid AEAD mic header");
        }
        let seq16 = u16::from_le_bytes([datagram[2], datagram[3]]);
        let timestamp = u32::from_le_bytes(datagram[4..8].try_into().unwrap());
        let roc = u32::from_le_bytes(datagram[12..16].try_into().unwrap());
        let seq64 = (u64::from(roc) << 16) | u64::from(seq16);
        if !self.replay.would_accept(seq64) {
            out.clear();
            bail!("replayed or stale mic packet seq {seq64}");
        }
        let aad = &datagram[..MIC_AEAD_HEADER_LEN];
        let body = &datagram[MIC_AEAD_HEADER_LEN..];
        let split = body.len() - TAG_LEN;
        let (ct, tag) = body.split_at(split);
        let nonce = stream_nonce(self.key_id, seq64);
        let _ = self.cipher.open_into(&nonce, aad, tag, ct, out)?;
        if out.is_empty() {
            out.clear();
            bail!("empty AEAD mic packet");
        }
        let accepted = self.replay.accept(seq64);
        debug_assert!(accepted);
        Ok((seq64, timestamp, out.as_slice()))
    }
}

/// Gated mic packet crypto preserving legacy Moonlight/Apollo AES-128-CBC when AEAD is not
/// negotiated.
pub enum MicPacketCrypto {
    LegacyCbc {
        key: [u8; 16],
        cbc: Box<CbcKey>,
        key_id: u32,
        single_pkcs7: bool,
        seq: u16,
    },
    Aead {
        sealer: Box<MicAeadSealer>,
        opener: Box<MicAeadOpener>,
    },
}

impl Drop for MicPacketCrypto {
    fn drop(&mut self) {
        if let Self::LegacyCbc { key, .. } = self {
            key.zeroize();
        }
    }
}

impl MicPacketCrypto {
    pub fn from_policy(
        policy: SessionCipherPolicy,
        rikey: &[u8; 16],
        key_id: u32,
        single_pkcs7: bool,
        exporter_secret: Option<&[u8; 32]>,
    ) -> Self {
        match policy {
            SessionCipherPolicy::LegacyMoonlight => Self::LegacyCbc {
                key: *rikey,
                cbc: Box::new(CbcKey::new(rikey)),
                key_id,
                single_pkcs7,
                seq: 0,
            },
            SessionCipherPolicy::AuthenticatedAead(suite) => {
                let root: &[u8] = exporter_secret.map_or(&rikey[..], |e| &e[..]);
                Self::Aead {
                    sealer: Box::new(MicAeadSealer::new(suite, root, key_id)),
                    opener: Box::new(MicAeadOpener::new(suite, root, key_id)),
                }
            }
        }
    }

    pub const fn is_aead(&self) -> bool {
        matches!(self, Self::Aead { .. })
    }

    pub fn seal_opus(&mut self, timestamp: u32, opus: &[u8], out: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::LegacyCbc {
                cbc,
                key_id,
                single_pkcs7,
                seq,
                ..
            } => {
                let iv = mic::iv(*key_id, *seq);
                out.clear();
                out.reserve(mic::HEADER + opus.len() + 32);
                out.push(0);
                out.push(mic::PACKET_TYPE_OPUS);
                out.extend_from_slice(&seq.to_le_bytes());
                out.extend_from_slice(&timestamp.to_le_bytes());
                out.extend_from_slice(&mic::MAGIC.to_le_bytes());
                if *single_pkcs7 {
                    cbc.seal_append(&iv, opus, out);
                } else {
                    let pad = (16 - opus.len() % 16) % 16;
                    if pad == 0 {
                        cbc.seal_append(&iv, opus, out);
                    } else if opus.len() + pad <= mic::MAX_PACKET_BYTES {
                        let mut stack = [0u8; mic::MAX_PACKET_BYTES];
                        stack[..opus.len()].copy_from_slice(opus);
                        stack[opus.len()..opus.len() + pad].fill(pad as u8);
                        cbc.seal_append(&iv, &stack[..opus.len() + pad], out);
                    } else {
                        let mut padded = Vec::with_capacity(opus.len() + pad);
                        padded.extend_from_slice(opus);
                        padded.resize(opus.len() + pad, pad as u8);
                        cbc.seal_append(&iv, &padded, out);
                    }
                }
                *seq = seq.wrapping_add(1);
                Ok(())
            }
            Self::Aead { sealer, .. } => {
                sealer.seal_opus(timestamp, opus, out)?;
                Ok(())
            }
        }
    }

    pub fn open_opus<'a>(&mut self, datagram: &[u8], out: &'a mut Vec<u8>) -> Result<&'a [u8]> {
        match self {
            Self::LegacyCbc {
                cbc,
                key_id,
                single_pkcs7,
                ..
            } => {
                let pkt = mic::parse(datagram)
                    .ok_or_else(|| anyhow::anyhow!("invalid legacy mic datagram"))?;
                if *single_pkcs7 {
                    mic::open_single_into(cbc, *key_id, &pkt, out)
                } else {
                    mic::open_into(cbc, *key_id, &pkt, out)
                }
            }
            Self::Aead { opener, .. } => {
                let (_, _, plain) = opener.open_opus(datagram, out)?;
                Ok(plain)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto as wire_crypto;
    use proptest::prelude::*;

    #[test]
    fn rfc8439_chacha20_poly1305_vector_and_ring_parity() {
        // RFC 8439 Section 2.8.2 test vector.
        let key: [u8; 32] = [
            0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d,
            0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b,
            0x9c, 0x9d, 0x9e, 0x9f,
        ];
        let nonce: [u8; 12] = [
            0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
        ];
        let aad: [u8; 12] = [
            0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
        ];
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let expected_ct: [u8; 114] = [
            0xd3, 0x1a, 0x8d, 0x34, 0x64, 0x8e, 0x60, 0xdb, 0x7b, 0x86, 0xaf, 0xbc, 0x53, 0xef,
            0x7e, 0xc2, 0xa4, 0xad, 0xed, 0x51, 0x29, 0x6e, 0x08, 0xfe, 0xa9, 0xe2, 0xb5, 0xa7,
            0x36, 0xee, 0x62, 0xd6, 0x3d, 0xbe, 0xa4, 0x5e, 0x8c, 0xa9, 0x67, 0x12, 0x82, 0xfa,
            0xfb, 0x69, 0xda, 0x92, 0x72, 0x8b, 0x1a, 0x71, 0xde, 0x0a, 0x9e, 0x06, 0x0b, 0x29,
            0x05, 0xd6, 0xa5, 0xb6, 0x7e, 0xcd, 0x3b, 0x36, 0x92, 0xdd, 0xbd, 0x7f, 0x2d, 0x77,
            0x8b, 0x8c, 0x98, 0x03, 0xae, 0xe3, 0x28, 0x09, 0x1b, 0x58, 0xfa, 0xb3, 0x24, 0xe4,
            0xfa, 0xd6, 0x75, 0x94, 0x55, 0x85, 0x80, 0x8b, 0x48, 0x31, 0xd7, 0xbc, 0x3f, 0xf4,
            0xde, 0xf0, 0x8e, 0x4b, 0x7a, 0x9d, 0xe5, 0x76, 0xd2, 0x65, 0x86, 0xce, 0xc6, 0x4b,
            0x61, 0x16,
        ];
        let expected_tag: [u8; 16] = [
            0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a, 0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60,
            0x06, 0x91,
        ];

        let chacha = ChaChaKey::new(&key);
        let (tag, ct) = chacha.seal(&nonce, &aad, plaintext).unwrap();
        assert_eq!(ct.as_slice(), expected_ct.as_slice());
        assert_eq!(tag, expected_tag);
        assert_eq!(chacha.open(&nonce, &aad, &tag, &ct).unwrap(), plaintext);

        // Cross-check against ring::aead::CHACHA20_POLY1305.
        let ring_key = ring::aead::LessSafeKey::new(
            ring::aead::UnboundKey::new(&ring::aead::CHACHA20_POLY1305, &key).unwrap(),
        );
        let mut ring_buf = plaintext.to_vec();
        let ring_tag = ring_key
            .seal_in_place_separate_tag(
                ring::aead::Nonce::assume_unique_for_key(nonce),
                ring::aead::Aad::from(&aad),
                &mut ring_buf,
            )
            .unwrap();
        assert_eq!(ring_buf, ct);
        assert_eq!(ring_tag.as_ref(), tag);
    }

    #[test]
    fn cipher_negotiation_gates_legacy_and_honors_arm_fallback_and_host_toggle() {
        assert_eq!(offered_cipher_mask(true, true), 0x07);
        assert_eq!(offered_cipher_mask(false, true), 0x05);
        assert_eq!(offered_cipher_mask(true, false), 0x03);
        assert_eq!(
            MediaSuite::from_cipher_mask_bit(MediaSuite::ChaCha20Poly1305.cipher_mask_bit()),
            Some(MediaSuite::ChaCha20Poly1305)
        );

        let legacy_client = ClientCipherCaps {
            supports_aead_media: false,
            has_fast_aes: false,
            is_low_aes_arm_tv: true,
            force_aes: false,
        };
        assert!(legacy_client.offered_suites().is_empty());
        assert_eq!(
            negotiate_session_cipher(
                HostCipherConfig::default(),
                false,
                &legacy_client.offered_suites(),
                true,
            ),
            SessionCipherPolicy::LegacyMoonlight
        );

        let arm_tv = ClientCipherCaps {
            supports_aead_media: true,
            has_fast_aes: false,
            is_low_aes_arm_tv: true,
            force_aes: false,
        };
        assert!(arm_tv.prefer_chacha20());
        assert_eq!(
            arm_tv.offered_suites(),
            vec![MediaSuite::ChaCha20Poly1305, MediaSuite::Aes128Gcm]
        );
        assert_eq!(arm_tv.video_cap_bits(), VIDEO_CAP_CHACHA20);
        assert_eq!(
            negotiate_session_cipher(
                HostCipherConfig::default(),
                true,
                &arm_tv.offered_suites(),
                false,
            ),
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::ChaCha20Poly1305)
        );
        assert_eq!(
            negotiate_session_cipher(
                HostCipherConfig {
                    chacha20_enabled: false,
                    allow_aead_media: true,
                },
                true,
                &arm_tv.offered_suites(),
                true,
            ),
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::Aes128Gcm)
        );

        let fast_aes_phone = ClientCipherCaps {
            supports_aead_media: true,
            has_fast_aes: true,
            is_low_aes_arm_tv: false,
            force_aes: false,
        };
        assert!(!fast_aes_phone.prefer_chacha20());
        assert_eq!(
            negotiate_session_cipher(
                HostCipherConfig::default(),
                true,
                &fast_aes_phone.offered_suites(),
                false,
            ),
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::Aes128Gcm)
        );
    }

    #[test]
    fn rikey_chacha20_key_derivation_matches_ring_hkdf() {
        let rikey = *b"0123456789abcdef";
        let rikey_id = 0x1122_3344u32;
        let ours = derive_chacha20_session_key(&rikey, rikey_id);

        struct Len32;
        impl ring::hkdf::KeyType for Len32 {
            fn len(&self) -> usize {
                32
            }
        }
        let salt = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, &rikey_id.to_be_bytes());
        let prk = salt.extract(&rikey);
        let mut theirs = [0u8; 32];
        prk.expand(&[CHACHA20_SESSION_KEY_INFO], Len32)
            .unwrap()
            .fill(&mut theirs)
            .unwrap();
        assert_eq!(*ours, theirs);
        assert_ne!(*ours, *derive_chacha20_session_key(&rikey, rikey_id + 1));
    }

    #[test]
    fn media_session_crypto_rotates_keys_and_isolates_directions() {
        for suite in [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305] {
            let keys = MediaKeys::derive(&[0x42; 32], suite);
            assert_ne!(keys.host_to_client, keys.client_to_host);
            let host = MediaSessionCrypto::new(&keys, StreamRole::Host, 8);
            let client = MediaSessionCrypto::new(&keys, StreamRole::Client, 8);
            for seq in [
                0u64,
                MEDIA_KEY_PACKETS - 1,
                MEDIA_KEY_PACKETS,
                3 * MEDIA_KEY_PACKETS + 5,
            ] {
                let mut pkt = vec![0xAA; 8];
                pkt.extend_from_slice(b"video shard payload");
                pkt.resize(pkt.len() + TAG_LEN, 0);
                let orig = pkt[..pkt.len() - TAG_LEN].to_vec();
                host.seal_wire(seq, &mut pkt).unwrap();
                assert!(host.open_wire(seq, &mut pkt.clone()).is_err());
                let mut bad_aad = pkt.clone();
                bad_aad[0] ^= 1;
                assert!(client.open_wire(seq, &mut bad_aad).is_err());
                assert!(client.open_wire(seq + 1, &mut pkt.clone()).is_err());
                let n = client.open_wire(seq, &mut pkt).unwrap();
                assert_eq!(&pkt[..n], orig.as_slice());
            }
        }
    }

    #[test]
    fn video_and_control_ciphers_preserve_legacy_and_support_chacha20() {
        let rikey = *b"0123456789abcdef";
        let exporter = [0x77u8; 32];

        // Legacy video matches raw AES-128-GCM with empty AAD.
        let legacy_video = VideoPacketCipher::for_policy(
            SessionCipherPolicy::LegacyMoonlight,
            &rikey,
            Some(&exporter),
        );
        let mut dg = Vec::new();
        legacy_video
            .seal_datagram(42, 7, b"nalu shard", &mut dg)
            .unwrap();
        let (expected_tag, expected_ct) =
            wire_crypto::gcm_seal(&rikey, &VideoPacketCipher::video_nonce(42), b"nalu shard")
                .unwrap();
        assert_eq!(&dg[16..32], &expected_tag);
        assert_eq!(&dg[32..], expected_ct.as_slice());
        let mut out = Vec::new();
        assert_eq!(
            legacy_video.open_datagram(&dg, &mut out).unwrap(),
            (7, &b"nalu shard"[..])
        );

        // ChaCha20 video authenticates frame header (both exporter and rikey-derived paths).
        let chacha_video = VideoPacketCipher::for_policy_with_key_id(
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::ChaCha20Poly1305),
            &rikey,
            999,
            None,
        );
        chacha_video
            .seal_datagram(99, 12, b"pyrowave shard", &mut dg)
            .unwrap();
        assert_eq!(
            chacha_video.open_datagram(&dg, &mut out).unwrap(),
            (12, &b"pyrowave shard"[..])
        );
        let mut tampered_frame = dg.clone();
        tampered_frame[12] ^= 1;
        assert!(
            chacha_video
                .open_datagram(&tampered_frame, &mut out)
                .is_err()
        );

        // Legacy control matches existing ControlCipher byte-for-byte.
        let legacy_ctl =
            ControlAeadCipher::for_policy(SessionCipherPolicy::LegacyMoonlight, &rikey, true, None);
        let sealed = legacy_ctl
            .seal(StreamRole::Host, 5, 0x0206, b"input")
            .unwrap();
        assert_eq!(
            sealed,
            ControlCipher::new(&rikey, true)
                .seal(5, 0x0206, b"input")
                .unwrap()
        );
        assert_eq!(
            legacy_ctl.open(StreamRole::Host, &sealed).unwrap(),
            (5, 0x0206, b"input".to_vec())
        );

        // ChaCha20 control isolates directions and matches production ControlCipher empty AAD.
        let chacha_ctl = ControlAeadCipher::for_policy(
            SessionCipherPolicy::AuthenticatedAead(MediaSuite::ChaCha20Poly1305),
            &rikey,
            true,
            Some(&exporter),
        );
        let sealed = chacha_ctl
            .seal(StreamRole::Host, 11, 0x0200, b"ping")
            .unwrap();
        assert_eq!(
            chacha_ctl.open(StreamRole::Host, &sealed).unwrap(),
            (11, 0x0200, b"ping".to_vec())
        );
        assert!(chacha_ctl.open(StreamRole::Client, &sealed).is_err());

        // Plain audio RTP packets must advance the RTP sequence number per packet.
        let mut plain_audio = AudioPacketCrypto::from_policy(
            SessionCipherPolicy::LegacyMoonlight,
            false,
            &rikey,
            0,
            None,
        );
        let mut pkt = Vec::new();
        let mut out_plain = Vec::new();
        for expected_seq in 0..3u16 {
            plain_audio
                .seal_rtp(expected_seq as u32 * 5, b"pcm", &mut pkt)
                .unwrap();
            assert_eq!(u16::from_be_bytes([pkt[2], pkt[3]]), expected_seq);
            assert_eq!(plain_audio.open_rtp(&pkt, &mut out_plain).unwrap(), b"pcm");
        }
    }

    #[test]
    fn audio_and_mic_aead_authenticate_headers_and_block_replays_after_auth_only() {
        let rikey = *b"fedcba9876543210";
        let exporter = [0x55u8; 32];

        // Legacy gating: LegacyMoonlight keeps CBC for both audio and mic.
        let mut legacy_audio = AudioPacketCrypto::from_policy(
            SessionCipherPolicy::LegacyMoonlight,
            true,
            &rikey,
            0x1234,
            Some(&exporter),
        );
        assert!(!legacy_audio.is_aead());
        let mut pkt = Vec::new();
        legacy_audio.seal_rtp(10, b"opus-frame", &mut pkt).unwrap();
        assert_eq!(pkt.len(), 12 + 16);
        let mut plain = Vec::new();
        assert_eq!(
            legacy_audio.open_rtp(&pkt, &mut plain).unwrap(),
            b"opus-frame"
        );

        for single in [true, false] {
            let mut legacy_mic = MicPacketCrypto::from_policy(
                SessionCipherPolicy::LegacyMoonlight,
                &rikey,
                0x5678,
                single,
                Some(&exporter),
            );
            assert!(!legacy_mic.is_aead());
            let mut buf = Vec::with_capacity(128);
            let ptr = buf.as_ptr();
            for (seq, sample) in [
                (0u16, &b"mic-frame"[..]),
                (1, &[0x42u8; 16]),
                (2, &[0x33u8; 31]),
            ] {
                legacy_mic.seal_opus(50, sample, &mut buf).unwrap();
                assert_eq!(buf.as_ptr(), ptr, "seal_opus must reuse output buffer");
                let expected = if single {
                    mic::seal_single(&rikey, 0x5678, seq, 50, sample)
                } else {
                    mic::seal(&rikey, 0x5678, seq, 50, sample)
                };
                assert_eq!(buf, expected);
                assert_eq!(legacy_mic.open_opus(&buf, &mut plain).unwrap(), sample);
            }
        }

        // Authenticated AEAD audio & mic for both AES-128-GCM and ChaCha20-Poly1305.
        for suite in [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305] {
            let policy = SessionCipherPolicy::AuthenticatedAead(suite);
            let mut audio =
                AudioPacketCrypto::from_policy(policy, true, &rikey, 0x99, Some(&exporter));
            assert!(audio.is_aead());
            let mut packets = Vec::new();
            for seq in 0..5u32 {
                let msg = format!("audio-{seq}");
                let mut dg = Vec::new();
                audio.seal_rtp(seq * 5, msg.as_bytes(), &mut dg).unwrap();
                packets.push((msg, dg));
            }
            // Forged packet with seq=0 must fail auth and NOT poison replay window.
            let mut forged = packets[0].1.clone();
            *forged.last_mut().unwrap() ^= 0xff;
            assert!(audio.open_rtp(&forged, &mut plain).is_err());

            // Tampered RTP timestamp (AAD) fails.
            let mut bad_ts = packets[0].1.clone();
            bad_ts[7] ^= 1;
            assert!(audio.open_rtp(&bad_ts, &mut plain).is_err());

            // Out-of-order delivery accepted once; replays rejected.
            assert_eq!(
                audio.open_rtp(&packets[3].1, &mut plain).unwrap(),
                packets[3].0.as_bytes()
            );
            assert_eq!(
                audio.open_rtp(&packets[0].1, &mut plain).unwrap(),
                packets[0].0.as_bytes()
            );
            assert!(audio.open_rtp(&packets[0].1, &mut plain).is_err());
            assert!(audio.open_rtp(&packets[3].1, &mut plain).is_err());

            // Mic AEAD + rollover across 16-bit boundary.
            let mut mic_sealer = MicAeadSealer::new(suite, &exporter, 0x100);
            let mut mic_opener = MicAeadOpener::new(suite, &exporter, 0x100);
            mic_sealer.next_seq = 65_535;
            for expected_seq in [65_535u64, 65_536, 65_537] {
                let mut dg = Vec::new();
                let seq = mic_sealer
                    .seal_opus(1000, b"voice-16bit-wrap", &mut dg)
                    .unwrap();
                assert_eq!(seq, expected_seq);
                let mut bad = dg.clone();
                bad[0] ^= 0x02;
                assert!(mic_opener.open_opus(&bad, &mut plain).is_err());
                let (got_seq, ts, opened) = mic_opener.open_opus(&dg, &mut plain).unwrap();
                assert_eq!(
                    (got_seq, ts, opened),
                    (expected_seq, 1000, &b"voice-16bit-wrap"[..])
                );
                assert!(mic_opener.open_opus(&dg, &mut plain).is_err());
            }
        }
    }

    #[test]
    fn replay_window_handles_reorder_jumps_and_u16_expansion() {
        let mut w = SlidingReplayWindow::audio();
        assert!(w.accept(100));
        assert!(w.accept(80));
        assert!(!w.accept(80));
        assert!(!w.accept(100));
        assert!(w.accept(AUDIO_REPLAY_WINDOW + 200));
        assert!(!w.accept(80));
        assert!(!w.accept(200));
        assert!(w.accept(201));

        assert_eq!(expand_u16_seq(None, 5), Some(5));
        assert_eq!(expand_u16_seq(Some(65_535), 0), Some(65_536));
        assert_eq!(expand_u16_seq(Some(65_536), 65_535), Some(65_535));
        assert_eq!(expand_u16_seq(Some(2), 65_530), None);
    }

    proptest! {
        #[test]
        fn aead_audio_and_mic_roundtrip_arbitrary_payloads_and_reject_tamper(
            payload in prop::collection::vec(any::<u8>(), 1..1024),
            key_id in any::<u32>(),
            ts in any::<u32>(),
            use_chacha in any::<bool>(),
            tamper_idx in 0usize..1056,
        ) {
            let suite = if use_chacha {
                MediaSuite::ChaCha20Poly1305
            } else {
                MediaSuite::Aes128Gcm
            };
            let secret = [0x3c; 32];
            let mut a_seal = AudioAeadSealer::new(suite, &secret, key_id);
            let mut a_open = AudioAeadOpener::new(suite, &secret, key_id);
            let mut dg = Vec::new();
            let mut out = Vec::new();
            a_seal.seal_rtp(97, ts, &payload, &mut dg).unwrap();
            let mut bad = dg.clone();
            let bit = tamper_idx % bad.len();
            bad[bit] ^= 1;
            prop_assert!(a_open.open_rtp(&bad, &mut out).is_err());
            let (seq, got_ts, plain) = a_open.open_rtp(&dg, &mut out).unwrap();
            prop_assert_eq!(seq, 0);
            prop_assert_eq!(got_ts, ts);
            prop_assert_eq!(plain, payload.as_slice());

            let mut m_seal = MicAeadSealer::new(suite, &secret, key_id);
            let mut m_open = MicAeadOpener::new(suite, &secret, key_id);
            m_seal.seal_opus(ts, &payload, &mut dg).unwrap();
            let mut bad_mic = dg.clone();
            let bit = tamper_idx % bad_mic.len();
            bad_mic[bit] ^= 1;
            prop_assert!(m_open.open_opus(&bad_mic, &mut out).is_err());
            let (seq, got_ts, plain) = m_open.open_opus(&dg, &mut out).unwrap();
            prop_assert_eq!(seq, 0);
            prop_assert_eq!(got_ts, ts);
            prop_assert_eq!(plain, payload.as_slice());
        }
    }
}
