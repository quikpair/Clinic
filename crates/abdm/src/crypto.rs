//! How ABDM encrypts a record for whoever asked (its reference tool is "Fidelius"): key agreement on Curve25519, the
//! key from HKDF-SHA256 salted with both nonces, AES-256-GCM. ABDM writes points in the curve's other (Weierstrass)
//! form, 65 bytes, with or without an X.509 wrapping; only the x coordinate goes into the agreement, so X25519 does
//! the work and the points are converted here.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use clinicflow_domain::fhir::instant;
use num_bigint::BigUint;
use ring::rand::{SecureRandom, SystemRandom};
use ring::{aead, agreement, hmac};
use serde_json::{Value, json};

fn big(hex: &str) -> BigUint {
    BigUint::parse_bytes(hex.as_bytes(), 16).expect("a constant")
}

struct Curve {
    p: BigUint,
    a: BigUint,
    b: BigUint,
    /// From X25519's u to this form's x: 486662 / 3.
    shift: BigUint,
}

impl Curve {
    fn new() -> Curve {
        Curve {
            p: big("7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed"),
            a: big("2aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa984914a144"),
            b: big("7b425ed097b425ed097b425ed097b425ed097b425ed097b4260b5e9c7710c864"),
            shift: big("2aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaad2451"),
        }
    }

    fn y_squared(&self, x: &BigUint) -> BigUint {
        ((x * x + &self.a) * x + &self.b) % &self.p
    }

    /// x (big-endian) of X25519's little-endian u.
    fn x(&self, u: &[u8]) -> BigUint {
        (BigUint::from_bytes_le(u) + &self.shift) % &self.p
    }

    /// The 65-byte point for our public key. Either y will do: both give the same agreement.
    fn point(&self, u: &[u8]) -> Option<Vec<u8>> {
        let x = self.x(u);
        let want = self.y_squared(&x);
        let mut y = want.modpow(&((&self.p + 3_u8) / 8_u8), &self.p);
        if (&y * &y) % &self.p != want {
            y = y * BigUint::from(2_u8).modpow(&((&self.p - 1_u8) / 4_u8), &self.p) % &self.p;
        }
        ((&y * &y) % &self.p == want).then(|| [&[4][..], &bytes(&x), &bytes(&y)].concat())
    }

    /// X25519's u from a point somebody sent, if it lies on the curve.
    fn u(&self, point: &[u8]) -> Option<Vec<u8>> {
        let (x, y) = (BigUint::from_bytes_be(&point[1..33]), BigUint::from_bytes_be(&point[33..65]));
        if x >= self.p || y >= self.p || (&y * &y) % &self.p != self.y_squared(&x) {
            return None;
        }
        let mut u = ((x + &self.p - &self.shift) % &self.p).to_bytes_le();
        u.resize(32, 0);
        Some(u)
    }
}

fn bytes(n: &BigUint) -> Vec<u8> {
    let b = n.to_bytes_be();
    [vec![0; 32 - b.len()], b].concat()
}

/// A key as sent: what wraps it (nothing, or X.509) and the point.
fn unwrap(key: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let raw = B64.decode(key.trim()).ok().filter(|r| r.len() >= 65 && r.len() <= 1024)?;
    let (wrapping, point) = raw.split_at(raw.len() - 65);
    (point[0] == 4).then(|| (wrapping.to_vec(), point.to_vec()))
}

fn mac(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data).as_ref().to_vec()
}

/// The AES key and the starting value for one transfer.
fn keys(shared_x: &[u8], ours: &[u8], theirs: &[u8]) -> (Vec<u8>, [u8; 12]) {
    let mixed: Vec<u8> = ours.iter().zip(theirs).map(|(a, b)| a ^ b).collect();
    let key = mac(&mac(&mixed[..20], shared_x), &[1]);
    (key, mixed[20..32].try_into().expect("12 bytes"))
}

fn lock(key: &[u8], iv: [u8; 12], plain: &[u8]) -> Option<String> {
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).ok()?);
    let mut text = plain.to_vec();
    key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(iv), aead::Aad::empty(), &mut text).ok()?;
    Some(B64.encode(text))
}

/// Encrypt one record for the asker's `keyMaterial`. Returns the text and our own `keyMaterial` for them. Every record
/// gets its own key pair: ABDM's scheme takes the starting value from the nonces, so a key must never be used twice.
pub fn seal(asker: &Value, plain: &[u8], now_ms: i64) -> Result<(String, Value), &'static str> {
    const BAD: &str = "The encryption key in the request is not right";
    let curve = Curve::new();
    let (wrapping, point) = asker["dhPublicKey"]["keyValue"].as_str().and_then(unwrap).ok_or(BAD)?;
    let theirs = curve.u(&point).ok_or(BAD)?;
    let their_nonce = asker["nonce"].as_str().and_then(|n| B64.decode(n.trim()).ok()).filter(|n| n.len() == 32).ok_or(BAD)?;
    let rng = SystemRandom::new();
    let mut nonce = [0u8; 32];
    rng.fill(&mut nonce).map_err(|_| BAD)?;
    let mine = agreement::EphemeralPrivateKey::generate(&agreement::X25519, &rng).map_err(|_| BAD)?;
    let public = curve.point(mine.compute_public_key().map_err(|_| BAD)?.as_ref()).ok_or(BAD)?;
    let text = agreement::agree_ephemeral(mine, &agreement::UnparsedPublicKey::new(&agreement::X25519, &theirs), |shared| {
        let (key, iv) = keys(&bytes(&curve.x(shared)), &nonce, &their_nonce);
        lock(&key, iv, plain)
    });
    let material = json!({
        "cryptoAlg": "ECDH", "curve": "Curve25519", "nonce": B64.encode(nonce),
        // Wrapped the way theirs was, so they can read it.
        "dhPublicKey": {"expiry": instant(now_ms + 86_400_000), "parameters": "Curve25519/32byte random key", "keyValue": B64.encode([wrapping, public].concat())},
    });
    Ok((text.map_err(|_| BAD)?.ok_or(BAD)?, material))
}

/// The asker's side, for tests and practice: a key pair of ABDM's kind and opening what `seal` made. Slow on purpose
/// simple arithmetic; never used with a clinic's own secrets.
pub mod asker {
    use super::*;

    type P = Option<(BigUint, BigUint)>;

    fn add(c: &Curve, a: P, b: P) -> P {
        let (Some((x1, y1)), Some((x2, y2))) = (&a, &b) else { return a.or(b) };
        let p = &c.p;
        let inverse = |n: BigUint| n.modpow(&(p - 2_u8), p);
        let slope = if x1 == x2 {
            if (y1 + y2) % p == BigUint::ZERO {
                return None;
            }
            (3_u8 * x1 * x1 + &c.a) * inverse((2_u8 * y1) % p) % p
        } else {
            (y2 + p - y1) * inverse((x2 + p - x1) % p) % p
        };
        let x = (&slope * &slope + p + p - x1 - x2) % p;
        let y = (slope * (x1 + p - &x) + p - y1) % p;
        Some((x, y))
    }

    fn times(c: &Curve, k: &BigUint, point: &[u8]) -> Option<(BigUint, BigUint)> {
        let mut step: P = Some((BigUint::from_bytes_be(&point[1..33]), BigUint::from_bytes_be(&point[33..65])));
        let mut sum: P = None;
        for i in 0..k.bits() {
            if k.bit(i) {
                sum = add(c, sum, step.clone());
            }
            step = add(c, step.clone(), step);
        }
        sum
    }

    /// Open a record with the asker's private key (base64, big-endian) and nonce, and the sender's `keyMaterial`.
    pub fn open(private: &str, nonce: &str, sender: &Value, text: &str) -> Option<Vec<u8>> {
        let c = Curve::new();
        let k = BigUint::from_bytes_be(&B64.decode(private).ok()?);
        let (_, point) = unwrap(sender["dhPublicKey"]["keyValue"].as_str()?)?;
        let (x, _) = times(&c, &k, &point)?;
        let (key, iv) = keys(&bytes(&x), &B64.decode(nonce).ok()?, &B64.decode(sender["nonce"].as_str()?).ok()?);
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).ok()?);
        let mut raw = B64.decode(text).ok()?;
        key.open_in_place(aead::Nonce::assume_unique_for_key(iv), aead::Aad::empty(), &mut raw).ok().map(|p| p.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The two key pairs and the message published with fidelius-cli.
    const ASKER: (&str, &str, &str) = (
        "DMxHPri8d7IT23KgLk281zZenMfVHSdeamq0RhwlIBk=",
        "BAheD5rUqTy4V5xR4/6HWmYpopu5CO+KO8BECS0udNqUTSNo91TIqIIy1A4Vh+F94c+n9vAcwXU2bGcfsI5f69Y=",
        "6uj1RdDUbcpI3lVMZvijkMC8Te20O4Bcyz0SyivX8Eg=",
    );
    const SENDER: (&str, &str) =
        ("BABVt+mpRLMXiQpIfEq6bj8hlXsdtXIxLsspmMgLNI1SR5mHgDVbjHO2A+U4QlMddGzqyEidzm1AkhtSxSO2Ahg=", "lmXgblZwotx+DfBgKJF0lZXtAXgBEYr5khh79Zytr2Y=");
    const X509: &str = "MIIBMTCB6gYHKoZIzj0CATCB3gIBATArBgcqhkjOPQEBAiB/////////////////////////////////////////7TBEBCAqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqYSRShRAQge0Je0Je0Je0Je0Je0Je0Je0Je0Je0Je0JgtenHcQyGQEQQQqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq0kWiCuGaG4oIa04B7dLHdI0UySPU1+bXxhsinpxaJ+ztPZAiAQAAAAAAAAAAAAAAAAAAAAFN753qL3nNZYEmMaXPXT7QIBCANCAAQIXg+a1Kk8uFecUeP+h1pmKaKbuQjvijvARAktLnTalE0jaPdUyKiCMtQOFYfhfeHPp/bwHMF1NmxnH7COX+vW";

    fn material(key: &str, nonce: &str) -> Value {
        json!({"dhPublicKey": {"keyValue": key}, "nonce": nonce})
    }

    #[test]
    fn opens_the_reference_message() {
        let text = "pzMvVZNNVtJzqPkkxcCbBUWgDEBy/mBXIeT2dJWI16ZAQnnXUb9lI+S4k8XK6mgZSKKSRIHkcNvJpllnBg548wUgavBa0vCRRwdL6kY6Yw==";
        let plain = asker::open(ASKER.0, ASKER.2, &material(SENDER.0, SENDER.1), text).unwrap();
        assert_eq!(plain, b"Wormtail should never have been Potter cottage's secret keeper.");
    }

    /// What we send opens with the reference key, whichever way the key was written.
    #[test]
    fn the_asker_can_open_ours() {
        for (key, wrapped) in [(ASKER.1, false), (X509, true)] {
            for n in 0..20 {
                let plain = format!("{{\"visit\":{n}}}");
                let (text, ours) = seal(&material(key, ASKER.2), plain.as_bytes(), 0).unwrap();
                assert_eq!(B64.decode(ours["dhPublicKey"]["keyValue"].as_str().unwrap()).unwrap().len() > 65, wrapped);
                assert_eq!(asker::open(ASKER.0, ASKER.2, &ours, &text).unwrap(), plain.as_bytes());
            }
        }
        let (a, ka) = seal(&material(ASKER.1, ASKER.2), b"same", 0).unwrap();
        let (b, kb) = seal(&material(ASKER.1, ASKER.2), b"same", 0).unwrap();
        assert!(a != b && ka["nonce"] != kb["nonce"]);
    }

    #[test]
    fn wrong_keys_are_refused() {
        let mut off = B64.decode(ASKER.1).unwrap();
        off[64] ^= 1;
        for key in [String::new(), B64.encode([4u8; 65]), B64.encode(off), B64.encode([9u8; 32]), "?".into()] {
            assert!(seal(&material(&key, ASKER.2), b"x", 0).is_err(), "{key}");
        }
        assert!(seal(&material(ASKER.1, "AAAA"), b"x", 0).is_err());
        assert!(seal(&Value::Null, b"x", 0).is_err());
    }
}
