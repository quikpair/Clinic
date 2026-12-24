//! How booking forms inside WhatsApp talk to us (Meta's Flows data API): the phone makes an AES-128-GCM key, wraps it
//! with our RSA key (OAEP, SHA-256), and the answer goes back under the same key with every bit of the IV turned over.
//! Only requests that carry Meta's signature get this far, so nobody can feed the RSA key guesses of their own.

use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{AesGcm, aes::Aes128};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use clinicflow_store::{StoreError, Tenants, now_ms};
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::rand_core::OsRng;
use rsa::sha2::Sha256;
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};

type Gcm = AesGcm<Aes128, U16>;

fn bad(what: &str) -> StoreError {
    StoreError::Invalid(format!("Booking form key: {what}"))
}

/// This server's key, made on first use and kept sealed next to the push key.
pub async fn key(tenants: &Tenants) -> Result<RsaPrivateKey, StoreError> {
    let db = tenants.control();
    let read = "SELECT private_sealed FROM push_keys WHERE id = 'flows'";
    let mut sealed: Option<String> = sqlx::query_scalar(read).fetch_optional(db.pool()).await?;
    if sealed.is_none() {
        let k = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut OsRng, 2048)).await.map_err(|_| bad("not made"))?.map_err(|_| bad("not made"))?;
        let private = tenants.sealer().seal(&B64.encode(k.to_pkcs8_der().map_err(|_| bad("not kept"))?.as_bytes()))?;
        let q = db.sql("INSERT INTO push_keys (id, public_key, private_sealed, created_at) VALUES ('flows', ?, ?, ?) ON CONFLICT (id) DO NOTHING");
        sqlx::query(&q).bind(public_pem(&k)?).bind(private).bind(now_ms()).execute(db.pool()).await?;
        // Read again: another request may have been first.
        sealed = sqlx::query_scalar(read).fetch_optional(db.pool()).await?;
    }
    let der = B64.decode(tenants.sealer().open(&sealed.ok_or_else(|| bad("missing"))?)?).map_err(|_| bad("not readable"))?;
    RsaPrivateKey::from_pkcs8_der(&der).map_err(|_| bad("not readable"))
}

pub fn public_pem(k: &RsaPrivateKey) -> Result<String, StoreError> {
    RsaPublicKey::from(k).to_public_key_pem(LineEnding::LF).map_err(|_| bad("not readable"))
}

/// A secret for one address, made from the key so that nothing more is kept.
pub fn secret_for(k: &RsaPrivateKey, url: &str) -> Result<String, StoreError> {
    let der = k.to_pkcs8_der().map_err(|_| bad("not readable"))?;
    let mac = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, der.as_bytes()), format!("quikpair-flow:{url}").as_bytes());
    Ok(format!("whsec_{}", mac.as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

/// The key and IV of one request, to answer it with.
pub struct Session {
    key: Vec<u8>,
    iv: Vec<u8>,
}

/// None: not for our key, or damaged.
pub fn open(k: &RsaPrivateKey, body: &Value) -> Option<(Value, Session)> {
    let part = |n: &str| B64.decode(body[n].as_str()?).ok();
    let (data, wrapped, iv) = (part("encrypted_flow_data")?, part("encrypted_aes_key")?, part("initial_vector")?);
    let key = k.decrypt_blinded(&mut OsRng, Oaep::new::<Sha256>(), &wrapped).ok()?;
    if key.len() != 16 || iv.len() != 16 {
        return None;
    }
    let plain = Gcm::new_from_slice(&key).ok()?.decrypt(iv.as_slice().into(), data.as_slice()).ok()?;
    Some((serde_json::from_slice(&plain).ok()?, Session { key, iv }))
}

impl Session {
    fn turned(&self) -> Vec<u8> {
        self.iv.iter().map(|b| !b).collect()
    }

    pub fn seal(&self, answer: &Value) -> Option<String> {
        let c = Gcm::new_from_slice(&self.key).ok()?;
        c.encrypt(self.turned().as_slice().into(), answer.to_string().as_bytes()).ok().map(|v| B64.encode(v))
    }

    /// What the phone reads (tests).
    pub fn read(&self, answer: &str) -> Option<Value> {
        let c = Gcm::new_from_slice(&self.key).ok()?;
        serde_json::from_slice(&c.decrypt(self.turned().as_slice().into(), B64.decode(answer).ok()?.as_slice()).ok()?).ok()
    }
}

/// What the phone sends (tests).
pub fn ask(public: &RsaPublicKey, payload: &Value) -> Option<(Value, Session)> {
    let s = Session { key: rand::random::<[u8; 16]>().to_vec(), iv: rand::random::<[u8; 16]>().to_vec() };
    let data = Gcm::new_from_slice(&s.key).ok()?.encrypt(s.iv.as_slice().into(), payload.to_string().as_bytes()).ok()?;
    let wrapped = public.encrypt(&mut OsRng, Oaep::new::<Sha256>(), &s.key).ok()?;
    Some((json!({"encrypted_flow_data": B64.encode(data), "encrypted_aes_key": B64.encode(wrapped), "initial_vector": B64.encode(&s.iv)}), s))
}
