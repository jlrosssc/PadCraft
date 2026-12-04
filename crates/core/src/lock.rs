//! Password locking: Argon2id for the key, ChaCha20-Poly1305 for the body.

use argon2::Argon2;
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::Aead};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LockInfo {
    /// The title stays readable so the note can be found in the list.
    pub title: String,
    pub salt: String,
    pub nonce: String,
}

fn cipher(password: &str, salt: &[u8]) -> Result<ChaCha20Poly1305> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(ChaCha20Poly1305::new(&key.into()))
}

pub fn encrypt(password: &str, title: &str, plain: &str) -> Result<(LockInfo, String)> {
    if password.is_empty() {
        return Err(Error::Invalid("the password is empty".into()));
    }
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut salt)
        .and_then(|()| getrandom::fill(&mut nonce))
        .map_err(|e| Error::Invalid(e.to_string()))?;
    let sealed = cipher(password, &salt)?
        .encrypt(&nonce.into(), plain.as_bytes())
        .map_err(|_| Error::Invalid("could not encrypt".into()))?;
    let info = LockInfo {
        title: title.into(),
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
    };
    Ok((info, STANDARD.encode(sealed)))
}

pub fn decrypt(password: &str, info: &LockInfo, body: &str) -> Result<String> {
    let bad = || Error::Invalid("the locked note is damaged".into());
    let salt = STANDARD.decode(&info.salt).map_err(|_| bad())?;
    let nonce: [u8; 12] = STANDARD.decode(&info.nonce).map_err(|_| bad())?.try_into().map_err(|_| bad())?;
    let sealed = STANDARD.decode(body.trim()).map_err(|_| bad())?;
    let plain = cipher(password, &salt)?
        .decrypt(&nonce.into(), sealed.as_slice())
        .map_err(|_| Error::WrongPassword)?;
    String::from_utf8(plain).map_err(|_| bad())
}
