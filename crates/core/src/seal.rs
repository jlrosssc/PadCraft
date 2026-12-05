//! Encryption between two PadCrafts, whatever carries the bytes.
//!
//! The link holds a secret and the owner's public key. The guest has a key of its own. Every
//! message is sealed with a key made from the secret and the X25519 agreement between the two, so
//! reading or forging one needs the link *and* one side's private key. The secret is never sent.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::{Error, Result};

const NONCE: usize = 24;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 bytes from 64 lowercase hex digits.
pub fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

pub fn public_key(private: &[u8; 32]) -> [u8; 32] {
    PublicKey::from(&StaticSecret::from(*private)).to_bytes()
}

fn digest(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in parts {
        h.update(part);
    }
    h.finalize().into()
}

/// What a request names a share by: it tells nothing about the secret.
pub fn share_id(secret: &str) -> String {
    hex(&digest(&[b"padcraft id v1", secret.as_bytes()]))
}

/// The key one guest and the owner share. `None` for a worthless public key.
pub fn session(secret: &str, mine: &[u8; 32], theirs: &[u8; 32]) -> Option<[u8; 32]> {
    let agreed = StaticSecret::from(*mine).diffie_hellman(&PublicKey::from(*theirs));
    agreed
        .was_contributory()
        .then(|| digest(&[b"padcraft key v1", secret.as_bytes(), agreed.as_bytes()]))
}

/// Nonce followed by ciphertext. `context` must match when opening.
pub fn seal(key: &[u8; 32], context: &[u8], text: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut nonce).map_err(|e| Error::Invalid(format!("no random numbers: {e}")))?;
    let sealed = XChaCha20Poly1305::new(key.into())
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: text, aad: context })
        .map_err(|_| Error::Invalid("could not encrypt".into()))?;
    Ok([nonce.as_slice(), &sealed].concat())
}

pub fn open(key: &[u8; 32], context: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = message.split_at_checked(NONCE)?;
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: sealed, aad: context })
        .ok()
}
