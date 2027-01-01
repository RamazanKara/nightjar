//! The password-protected envelope of a Nightjar backup: AES-256-GCM under a key from
//! PBKDF2-HMAC-SHA256, its header bound as associated data. The same bytes as Android's
//! `BackupCrypto`, so either app tells a wrong password from a file that is no backup.
//!
//! Designed after Moonlight V+'s encrypted backup model
//! (https://github.com/qiin2333/moonlight-vplus, BACKUP_AND_MIGRATION_EN.md, GPL-3.0).

use std::num::NonZeroU32;

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::pbkdf2::{PBKDF2_HMAC_SHA256, derive};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::http::der::{base64_decode, base64_encode};

const FORMAT: &str = "nightjar-backup-v1";
const VERSION: u32 = 1;
const KDF: &str = "PBKDF2-HMAC-SHA256";
const CIPHER: &str = "AES-256-GCM";
/// Android writes 210,000, which its own arithmetic takes about as long for. Both read either.
const ITERATIONS: u32 = 600_000;
const MIN_ITERATIONS: u32 = 10_000;
const MAX_ITERATIONS: u32 = 2_000_000;
const SALT_BYTES: usize = 16;
const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

/// The largest backup either app writes or reads.
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// Not a backup of Nightjar's, or a damaged one.
    NotABackup,
    /// Made by a newer Nightjar.
    Newer,
    /// The password is wrong, or the file was changed: the cipher cannot tell which.
    WrongPassword,
    TooLarge,
    /// The system gave no random numbers.
    NoRandom,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    kdf: String,
    iterations: u32,
    cipher: String,
    salt: String,
    iv: String,
    ciphertext: String,
}

impl Envelope {
    fn associated(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            self.format, self.version, self.kdf, self.iterations, self.cipher, self.salt, self.iv
        )
    }
}

fn key(password: &str, salt: &[u8], iterations: u32) -> Option<LessSafeKey> {
    let mut bytes = [0; 32];
    derive(
        PBKDF2_HMAC_SHA256,
        NonZeroU32::new(iterations)?,
        salt,
        password.as_bytes(),
        &mut bytes,
    );
    UnboundKey::new(&AES_256_GCM, &bytes)
        .ok()
        .map(LessSafeKey::new)
}

/// `plain` as a backup file's text, for this password. Takes some tenths of a second on purpose.
pub fn seal(plain: &[u8], password: &str) -> Result<String, BackupError> {
    let mut salt = [0; SALT_BYTES];
    let mut iv = [0; IV_BYTES];
    let random = SystemRandom::new();
    random
        .fill(&mut salt)
        .and_then(|()| random.fill(&mut iv))
        .map_err(|_| BackupError::NoRandom)?;
    seal_with(plain, password, &salt, iv, ITERATIONS)
}

fn seal_with(
    plain: &[u8],
    password: &str,
    salt: &[u8; SALT_BYTES],
    iv: [u8; IV_BYTES],
    iterations: u32,
) -> Result<String, BackupError> {
    let mut envelope = Envelope {
        format: FORMAT.into(),
        version: VERSION,
        kdf: KDF.into(),
        iterations,
        cipher: CIPHER.into(),
        salt: base64_encode(salt),
        iv: base64_encode(&iv),
        ciphertext: String::new(),
    };
    let key = key(password, salt, iterations).ok_or(BackupError::NoRandom)?;
    let mut sealed = plain.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(iv),
        Aad::from(envelope.associated()),
        &mut sealed,
    )
    .map_err(|_| BackupError::TooLarge)?;
    envelope.ciphertext = base64_encode(&sealed);
    let text = serde_json::to_string(&envelope).map_err(|_| BackupError::TooLarge)?;
    if text.len() > MAX_FILE_BYTES {
        return Err(BackupError::TooLarge);
    }
    Ok(text)
}

/// What [`seal`], or Android, put into the file `text`.
pub fn open(text: &str, password: &str) -> Result<Vec<u8>, BackupError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(BackupError::TooLarge);
    }
    let envelope: Envelope = serde_json::from_str(text).map_err(|_| BackupError::NotABackup)?;
    if envelope.format != FORMAT {
        // The next format would keep the name and count up.
        return Err(if envelope.format.starts_with("nightjar-backup-v") {
            BackupError::Newer
        } else {
            BackupError::NotABackup
        });
    }
    if envelope.version > VERSION {
        return Err(BackupError::Newer);
    }
    if envelope.version != VERSION
        || envelope.kdf != KDF
        || envelope.cipher != CIPHER
        || !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&envelope.iterations)
    {
        return Err(BackupError::NotABackup);
    }
    let field = |text: &str| base64_decode(text).map_err(|_| BackupError::NotABackup);
    let salt = field(&envelope.salt)?;
    let iv = field(&envelope.iv)?;
    let mut sealed = field(&envelope.ciphertext)?;
    let iv: [u8; IV_BYTES] = iv.try_into().map_err(|_| BackupError::NotABackup)?;
    if salt.len() != SALT_BYTES || sealed.len() < TAG_BYTES {
        return Err(BackupError::NotABackup);
    }
    let key = key(password, &salt, envelope.iterations).ok_or(BackupError::NotABackup)?;
    let length = key
        .open_in_place(
            Nonce::assume_unique_for_key(iv),
            Aad::from(envelope.associated()),
            &mut sealed,
        )
        .map_err(|_| BackupError::WrongPassword)?
        .len();
    sealed.truncate(length);
    Ok(sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made with OpenSSL's AES-256-GCM and Python's PBKDF2 from Android's description of the
    /// format; `ClientBackupTest` opens the same text.
    const FROM_OUTSIDE: &str = r#"{"format":"nightjar-backup-v1","version":1,"kdf":"PBKDF2-HMAC-SHA256","iterations":10000,"cipher":"AES-256-GCM","salt":"AAECAwQFBgcICQoLDA0ODw==","iv":"ZGVmZ2hpamtsbW5v","ciphertext":"1HknOsYar5Q4eN3HZnQFrktrpATW8WUSC+d5cfGFk7ut7CUPWInqDT/laarkAPzLdQ=="}"#;
    const PASSWORD: &str = "Käse 7";
    const PLAIN: &[u8] = br#"{"schemaVersion":1,"sections":{}}"#;

    #[test]
    fn both_apps_read_and_write_the_same_bytes() {
        assert_eq!(open(FROM_OUTSIDE, PASSWORD).unwrap(), PLAIN);
        let salt = std::array::from_fn(|i| i as u8);
        let iv = std::array::from_fn(|i| 100 + i as u8);
        assert_eq!(
            seal_with(PLAIN, PASSWORD, &salt, iv, 10_000).unwrap(),
            FROM_OUTSIDE
        );
    }

    #[test]
    fn a_backup_opens_with_its_password_alone_and_not_after_a_change() {
        let text = seal_with(b"secret", "right", &[1; 16], [2; 12], MIN_ITERATIONS).unwrap();
        assert_eq!(open(&text, "right").unwrap(), b"secret");
        assert_eq!(open(&text, "wrong"), Err(BackupError::WrongPassword));
        // The header is bound too: a weaker key count cannot be written into it.
        let changed = text.replace("\"iterations\":10000", "\"iterations\":10001");
        assert_ne!(changed, text);
        assert_eq!(open(&changed, "right"), Err(BackupError::WrongPassword));
        assert!(!text.contains("secret"));
    }

    #[test]
    fn other_files_and_newer_backups_are_told_apart() {
        for text in ["", "{}", "[]", "not json", r#"{"format":"other"}"#] {
            assert_eq!(open(text, "p"), Err(BackupError::NotABackup), "{text}");
        }
        let newer = FROM_OUTSIDE.replace("nightjar-backup-v1", "nightjar-backup-v2");
        assert_eq!(open(&newer, PASSWORD), Err(BackupError::Newer));
        // Neither a cheap key nor one that would take minutes.
        for count in ["1", "4000000000"] {
            let text = FROM_OUTSIDE.replace("10000", count);
            assert_eq!(open(&text, PASSWORD), Err(BackupError::NotABackup));
        }
        let short = FROM_OUTSIDE.replace("ZGVmZ2hpamtsbW5v", "ZGVm");
        assert_eq!(open(&short, PASSWORD), Err(BackupError::NotABackup));
        let large = " ".repeat(MAX_FILE_BYTES + 1);
        assert_eq!(open(&large, PASSWORD), Err(BackupError::TooLarge));
    }
}
