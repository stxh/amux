//! Credential vault: Argon2id key derivation + AES-256-GCM sealing.
//!
//! SSH passwords and key passphrases are never written to disk in plaintext.
//! A master password is stretched into a 32-byte key with Argon2id; every
//! secret is then sealed with AES-256-GCM, bound to the host's path with
//! associated data so a ciphertext cannot be moved between entries.
//!
//! The key lives in memory only for the session, wrapped in [`VaultKey`] so it
//! is wiped on drop / lock.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::{Zeroize, ZeroizeOnDrop};

pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;

/// Plaintext sealed into the store's `check` field to verify a password.
pub const CHECK_PLAINTEXT: &[u8] = b"amux-ssh-vault-v1";
/// Associated data for the check blob.
pub const CHECK_AAD: &[u8] = b"amux-ssh-vault-check";

/// A derived key, wiped when the vault locks or the app exits.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct VaultKey([u8; KEY_LEN]);

impl VaultKey {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for VaultKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VaultKey(<redacted>)")
    }
}

/// An AEAD nonce and ciphertext, ready for base64 in the store file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub nonce: Vec<u8>,
    pub data: Vec<u8>,
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    getrandom::getrandom(&mut buf).map_err(|e| format!("系统随机数不可用: {e}"))?;
    Ok(buf)
}

/// Fresh salt for a new vault.
pub fn new_salt() -> Result<Vec<u8>, String> {
    random_bytes(SALT_LEN)
}

/// Stretch a master password into the vault key.
pub fn derive_key(password: &str, salt: &[u8]) -> Result<VaultKey, String> {
    // 64 MiB / 3 passes: strong enough for a human password, still quick
    // enough to unlock in one keystroke.
    let params = Params::new(64 * 1024, 3, 1, Some(KEY_LEN))
        .map_err(|e| format!("Argon2 参数无效: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; KEY_LEN];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("密钥派生失败: {e}"))?;
    Ok(VaultKey(key))
}

fn cipher(key: &VaultKey) -> Result<Aes256Gcm, String> {
    Aes256Gcm::new_from_slice(key.as_bytes()).map_err(|e| format!("密钥长度错误: {e}"))
}

/// Seal `plaintext`, binding it to `aad` (the host path).
pub fn seal(key: &VaultKey, aad: &[u8], plaintext: &[u8]) -> Result<Sealed, String> {
    let nonce = random_bytes(NONCE_LEN)?;
    let cipher = cipher(key)?;
    let data = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| "加密失败".to_string())?;
    Ok(Sealed { nonce, data })
}

/// Open a sealed secret. A wrong key, a tampered ciphertext or a moved blob
/// (different `aad`) all fail here.
pub fn open(key: &VaultKey, aad: &[u8], sealed: &Sealed) -> Result<Vec<u8>, String> {
    if sealed.nonce.len() != NONCE_LEN {
        return Err("密文 nonce 长度错误".to_string());
    }
    let cipher = cipher(key)?;
    cipher
        .decrypt(
            Nonce::from_slice(&sealed.nonce),
            Payload {
                msg: &sealed.data,
                aad,
            },
        )
        .map_err(|_| "解密失败: 密码错误或数据已损坏".to_string())
}

/// Base64 for the TOML fields (single line, no control characters).
pub fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn unb64(text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|e| format!("base64 解码失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> VaultKey {
        derive_key("correct horse battery staple", b"0123456789abcdef").unwrap()
    }

    #[test]
    fn secrets_round_trip() {
        let key = key();
        let sealed = seal(&key, b"work/prod/db1", b"hunter2").unwrap();
        assert_ne!(sealed.data, b"hunter2");
        let plain = open(&key, b"work/prod/db1", &sealed).unwrap();
        assert_eq!(plain, b"hunter2");
    }

    #[test]
    fn a_wrong_password_fails() {
        let sealed = seal(&key(), b"host", b"secret").unwrap();
        let wrong = derive_key("wrong password", b"0123456789abcdef").unwrap();
        assert!(open(&wrong, b"host", &sealed).is_err());
    }

    #[test]
    fn a_moved_ciphertext_fails() {
        let key = key();
        let sealed = seal(&key, b"group/a", b"secret").unwrap();
        assert!(open(&key, b"group/b", &sealed).is_err());
    }

    #[test]
    fn a_tampered_ciphertext_fails() {
        let key = key();
        let mut sealed = seal(&key, b"host", b"secret").unwrap();
        sealed.data[0] ^= 0xff;
        assert!(open(&key, b"host", &sealed).is_err());
    }

    #[test]
    fn base64_round_trips_binary() {
        let raw: Vec<u8> = (0u8..=255).collect();
        assert_eq!(unb64(&b64(&raw)).unwrap(), raw);
    }
}
