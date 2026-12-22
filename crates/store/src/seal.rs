//! Sealing secrets at rest (database URLs, WhatsApp business tokens): XChaCha20-Poly1305 with a server key.

use crate::{Result, StoreError};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use std::fmt;

#[derive(Clone)]
pub struct Sealer {
    key: [u8; 32],
}

impl fmt::Debug for Sealer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sealer(…)")
    }
}

impl Sealer {
    /// From a base64 32-byte key (`CLINICFLOW_SEAL_KEY`).
    pub fn from_base64(s: &str) -> Result<Sealer> {
        let bytes = B64.decode(s.trim()).map_err(|e| StoreError::Seal(e.to_string()))?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| StoreError::Seal("key must be 32 bytes".into()))?;
        Ok(Sealer { key })
    }

    pub fn generate_base64() -> String {
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        B64.encode(k)
    }

    pub fn seal(&self, plain: &str) -> Result<String> {
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let mut nonce = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = cipher.encrypt(XNonce::from_slice(&nonce), plain.as_bytes()).map_err(|e| StoreError::Seal(e.to_string()))?;
        let mut out = nonce.to_vec();
        out.extend(ct);
        Ok(B64.encode(out))
    }

    pub fn open(&self, sealed: &str) -> Result<String> {
        let raw = B64.decode(sealed).map_err(|e| StoreError::Seal(e.to_string()))?;
        if raw.len() < 25 {
            return Err(StoreError::Seal("too short".into()));
        }
        let (nonce, ct) = raw.split_at(24);
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let plain = cipher.decrypt(XNonce::from_slice(nonce), ct).map_err(|_| StoreError::Seal("cannot open (wrong key?)".into()))?;
        String::from_utf8(plain).map_err(|e| StoreError::Seal(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Sealer::from_base64(&Sealer::generate_base64()).unwrap();
        let sealed = s.seal("EAAG-token").unwrap();
        assert!(!sealed.contains("EAAG"));
        assert_eq!(s.open(&sealed).unwrap(), "EAAG-token");
        let other = Sealer::from_base64(&Sealer::generate_base64()).unwrap();
        assert!(other.open(&sealed).is_err());
    }
}
