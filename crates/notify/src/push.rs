//! Web push (port step 9e): notifications on a patient's own phone through the browser's push service, encrypted so
//! only that browser can read them (RFC 8291) and signed with this server's own key pair (VAPID, RFC 8292), which is
//! made on first use and kept sealed in the control database.

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64};
use clinicflow_store::repo::portal::Phone;
use clinicflow_store::{StoreError, Tenants, now_ms};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use ring::{aead, agreement, hmac};
use serde_json::{Value, json};

/// Browsers' own push services. A phone's address comes from outside, so nothing else is ever called.
const SERVICES: [&str; 5] = ["fcm.googleapis.com", "updates.push.services.mozilla.com", ".push.services.mozilla.com", ".push.apple.com", ".notify.windows.com"];

/// Undelivered notifications are dropped after this long: "It is your turn" is useless tomorrow.
const TTL_SECONDS: i64 = 12 * 3600;

fn bad(what: &str) -> StoreError {
    StoreError::Invalid(format!("web push: {what}"))
}

/// The `https://host` of a phone's address, when it belongs to a browser's push service.
pub fn origin(endpoint: &str) -> Option<String> {
    let host = endpoint.strip_prefix("https://")?.split('/').next()?;
    let plain = host.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-'));
    let known = SERVICES.iter().any(|s| if s.starts_with('.') { host.ends_with(s) } else { host == *s });
    (plain && known && endpoint.len() <= 1000 && endpoint.chars().all(|c| c.is_ascii_graphic())).then(|| format!("https://{host}"))
}

fn sha(key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let mut c = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    parts.iter().for_each(|p| c.update(p));
    c.sign().as_ref().to_vec()
}

fn unb64(s: &str, len: usize) -> Result<Vec<u8>, StoreError> {
    B64.decode(s.trim_end_matches('=')).ok().filter(|v| v.len() == len).ok_or_else(|| bad("the phone's keys are not right"))
}

/// RFC 8291 after the key agreement: the `aes128gcm` body.
fn seal(plain: &[u8], shared: &[u8], theirs: &[u8], ours: &[u8], auth: &[u8], salt: &[u8]) -> Result<Vec<u8>, StoreError> {
    let ikm = sha(&sha(auth, &[shared]), &[b"WebPush: info\0", theirs, ours, &[1]]);
    let prk = sha(salt, &[&ikm]);
    let key = sha(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]]);
    let nonce = sha(&prk, &[b"Content-Encoding: nonce\0", &[1]]);
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &key[..16]).map_err(|_| bad("key"))?);
    let nonce = aead::Nonce::try_assume_unique_for_key(&nonce[..12]).map_err(|_| bad("nonce"))?;
    let mut text = plain.to_vec();
    text.push(2); // the last (only) record
    key.seal_in_place_append_tag(nonce, aead::Aad::empty(), &mut text).map_err(|_| bad("sealing"))?;
    let mut out = salt.to_vec();
    out.extend(4096_u32.to_be_bytes());
    out.push(ours.len() as u8);
    out.extend(ours);
    out.extend(text);
    Ok(out)
}

fn encrypt(plain: &[u8], phone: &Phone) -> Result<Vec<u8>, StoreError> {
    let (theirs, auth) = (unb64(&phone.p256dh, 65)?, unb64(&phone.auth, 16)?);
    let rng = SystemRandom::new();
    let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| bad("key"))?;
    let ours = mine.compute_public_key().map_err(|_| bad("key"))?;
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| bad("salt"))?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &theirs);
    agreement::agree_ephemeral(mine, &peer, |shared| seal(plain, shared, &theirs, ours.as_ref(), &auth, &salt))
        .map_err(|_| bad("the phone's keys are not right"))?
}

/// Refuse a phone we could never reach, before it is saved.
pub fn check(phone: &Phone) -> Result<(), StoreError> {
    origin(&phone.endpoint).ok_or_else(|| bad("this browser's notification service is not known"))?;
    encrypt(b"", phone).map(|_| ())
}

/// This server's key pair.
pub struct Keys {
    pair: EcdsaKeyPair,
    /// What the browser is given to subscribe with.
    pub public: String,
}

pub async fn keys(tenants: &Tenants) -> Result<Keys, StoreError> {
    let db = tenants.control();
    let read = "SELECT private_sealed FROM push_keys WHERE id = 'vapid'";
    let mut sealed: Option<String> = sqlx::query_scalar(read).fetch_optional(db.pool()).await?;
    if sealed.is_none() {
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).map_err(|_| bad("key"))?;
        let public = pair(pkcs8.as_ref())?.public;
        let q = db.sql("INSERT INTO push_keys (id, public_key, private_sealed, created_at) VALUES ('vapid', ?, ?, ?) ON CONFLICT (id) DO NOTHING");
        let private = tenants.sealer().seal(&STANDARD.encode(pkcs8.as_ref()))?;
        sqlx::query(&q).bind(public).bind(private).bind(now_ms()).execute(db.pool()).await?;
        // Read again: another request may have been first.
        sealed = sqlx::query_scalar(read).fetch_optional(db.pool()).await?;
    }
    let private = tenants.sealer().open(&sealed.ok_or_else(|| bad("no key"))?)?;
    pair(&STANDARD.decode(private).map_err(|_| bad("key"))?)
}

fn pair(pkcs8: &[u8]) -> Result<Keys, StoreError> {
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8, &SystemRandom::new()).map_err(|_| bad("key"))?;
    let public = B64.encode(pair.public_key().as_ref());
    Ok(Keys { pair, public })
}

impl Keys {
    /// `Authorization: vapid t=…, k=…` for one push service.
    fn authorization(&self, origin: &str, now: i64) -> Result<String, StoreError> {
        let contact = std::env::var("PUSH_CONTACT").ok().filter(|c| !c.is_empty()).unwrap_or_else(|| "https://quikpair.com".into());
        let part = |v: Value| B64.encode(v.to_string());
        let head = format!("{}.{}", part(json!({"typ": "JWT", "alg": "ES256"})), part(json!({"aud": origin, "exp": now / 1000 + 6 * 3600, "sub": contact})));
        let sign = self.pair.sign(&SystemRandom::new(), head.as_bytes()).map_err(|_| bad("signing"))?;
        Ok(format!("vapid t={head}.{}, k={}", B64.encode(sign.as_ref()), self.public))
    }
}

/// Posts to the push service; the tests use their own.
#[async_trait]
pub trait Post: Send + Sync {
    /// The HTTP status.
    async fn post(&self, endpoint: &str, authorization: &str, ttl: i64, body: Vec<u8>) -> Result<u16, String>;
}

pub struct Http(reqwest::Client);

impl Default for Http {
    fn default() -> Http {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).redirect(reqwest::redirect::Policy::none());
        Http(http.build().expect("http client"))
    }
}

#[async_trait]
impl Post for Http {
    async fn post(&self, endpoint: &str, authorization: &str, ttl: i64, body: Vec<u8>) -> Result<u16, String> {
        let r = self.0.post(endpoint).header("Authorization", authorization).header("Content-Encoding", "aes128gcm");
        let r = r.header("Content-Type", "application/octet-stream").header("TTL", ttl).header("Urgency", "high").body(body);
        r.send().await.map(|r| r.status().as_u16()).map_err(|e| e.without_url().to_string())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    /// The patient turned notifications off, or the browser is gone.
    Gone,
    Failed(String),
}

/// Send one notification to one phone.
pub async fn send(http: &dyn Post, keys: &Keys, phone: &Phone, title: &str, body: &str) -> Outcome {
    let Some(origin) = origin(&phone.endpoint) else { return Outcome::Gone };
    let text = json!({"title": title, "body": body, "url": phone.link}).to_string();
    let made = keys.authorization(&origin, now_ms()).and_then(|a| Ok((a, encrypt(text.as_bytes(), phone)?)));
    let (authorization, sealed) = match made {
        Ok(m) => m,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    match http.post(&phone.endpoint, &authorization, TTL_SECONDS, sealed).await {
        Ok(200..=299) => Outcome::Sent,
        Ok(404 | 410) => Outcome::Gone,
        Ok(s) => Outcome::Failed(format!("the push service answered {s}")),
        Err(e) => Outcome::Failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example of RFC 8291, appendix A.
    #[test]
    fn rfc_8291_example() {
        let d = |s: &str| B64.decode(s).unwrap();
        let out = seal(
            b"When I grow up, I want to be a watermelon",
            &d("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"),
            &d("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &d("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"),
            &d("BTBZMqHH6r4Tts7J_aSIgg"),
            &d("DGv6ra1nlYgDCS1FRnbzlw"),
        )
        .unwrap();
        assert_eq!(
            B64.encode(out),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn only_browsers_push_services() {
        assert_eq!(origin("https://fcm.googleapis.com/fcm/send/abc").as_deref(), Some("https://fcm.googleapis.com"));
        assert_eq!(origin("https://web.push.apple.com/Qx").as_deref(), Some("https://web.push.apple.com"));
        for bad in [
            "http://fcm.googleapis.com/x",
            "https://fcm.googleapis.com.evil.example/x",
            "https://fcm.googleapis.com@127.0.0.1/x",
            "https://fcm.googleapis.com:8080/x",
            "https://127.0.0.1/x",
            "https://evilpush.apple.com/x",
        ] {
            assert_eq!(origin(bad), None, "{bad}");
        }
    }

    #[test]
    fn signed_for_the_service() {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
        let k = pair(doc.as_ref()).unwrap();
        let a = k.authorization("https://fcm.googleapis.com", 1_766_400_000_000).unwrap();
        let (jwt, key) = a.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
        assert_eq!(key, k.public);
        let (head, sign) = jwt.rsplit_once('.').unwrap();
        let peer = ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, B64.decode(key).unwrap());
        peer.verify(head.as_bytes(), &B64.decode(sign).unwrap()).unwrap();
        let claims: Value = serde_json::from_slice(&B64.decode(head.split_once('.').unwrap().1).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
    }
}
