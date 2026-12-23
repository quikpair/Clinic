//! Putting files into, and reading them from, S3-compatible storage (Cloudflare R2, Amazon S3, Supabase, Backblaze B2,
//! MinIO…), port step 9d. Requests are signed here (AWS Signature Version 4), so no provider's library is needed. A new
//! file tries the accounts in order and, when none takes it, stays on this server's disk: an upload is never lost
//! because a provider is down.

use crate::AppState;
use clinicflow_store::storage::{self, Account};
use clinicflow_store::{Tenant, now_ms};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// `documents.disk` for a file on this server.
pub const LOCAL: &str = "local";

pub struct Place {
    /// `local` or a storage account's id.
    pub disk: String,
}

fn hmac(key: &[u8], text: &str) -> Vec<u8> {
    // HMAC takes a key of any length, so this cannot fail.
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(text.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// Percent-encode a path the way the signature needs it: letters, digits, `-_.~` and `/` stay.
fn encode(path: &str) -> String {
    path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

struct Signed {
    amz_date: String,
    payload: String,
    authorization: String,
}

fn host_of(a: &Account) -> &str {
    a.endpoint.split_once("://").map(|x| x.1).unwrap_or(&a.endpoint)
}

/// AWS Signature Version 4 for a request without a query. `amz_date` is `YYYYMMDDTHHMMSSZ`.
fn sign(a: &Account, secret: &str, method: &str, path: &str, payload: String, amz_date: &str) -> Signed {
    let (host, region, key_id) = (host_of(a), &a.region, &a.key_id);
    let headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical = format!("{method}\n{path}\n\nhost:{host}\nx-amz-content-sha256:{payload}\nx-amz-date:{amz_date}\n\n{headers}\n{payload}");
    let day = &amz_date[..8];
    let scope = format!("{day}/{region}/s3/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex::encode(Sha256::digest(canonical.as_bytes())));
    let key = [region.as_str(), "s3", "aws4_request"].iter().fold(hmac(format!("AWS4{secret}").as_bytes(), day), |k, part| hmac(&k, part));
    let signature = hex::encode(hmac(&key, &to_sign));
    Signed {
        authorization: format!("AWS4-HMAC-SHA256 Credential={key_id}/{scope}, SignedHeaders={headers}, Signature={signature}"),
        amz_date: amz_date.to_owned(),
        payload,
    }
}

/// One request to an account. The error is safe to show a super admin: it never carries the keys.
async fn call(a: &Account, secret: &str, method: reqwest::Method, key: &str, body: Vec<u8>, mime: Option<&str>) -> Result<Vec<u8>, String> {
    let full = if a.prefix.is_empty() { key.to_owned() } else { format!("{}/{key}", a.prefix) };
    let path = format!("/{}/{}", encode(&a.bucket), encode(&full));
    let at = clinicflow_domain::fhir::instant(now_ms());
    let amz: String = at.split('.').next().unwrap_or(&at).chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>() + "Z";
    let s = sign(a, secret, method.as_str(), &path, hex::encode(Sha256::digest(&body)), &amz);
    let client =
        reqwest::Client::builder().connect_timeout(Duration::from_secs(8)).timeout(Duration::from_secs(60)).redirect(reqwest::redirect::Policy::none()).build();
    let client = client.map_err(|_| "Could not start a connection".to_string())?;
    let mut r = client
        .request(method.clone(), format!("{}{path}", a.endpoint))
        .header("x-amz-date", s.amz_date)
        .header("x-amz-content-sha256", s.payload)
        .header("authorization", s.authorization);
    if let Some(m) = mime {
        r = r.header("content-type", m);
    }
    if method == reqwest::Method::PUT {
        r = r.body(body);
    }
    let res = r.send().await.map_err(|e| if e.is_timeout() { "It did not answer in time".to_string() } else { "Could not connect to it".to_string() })?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|_| "The answer broke off".to_string())?;
    if status.is_success() {
        return Ok(bytes.to_vec());
    }
    // S3 errors are small XML: `<Code>AccessDenied</Code>`.
    let text = String::from_utf8_lossy(&bytes);
    let code = text.split_once("<Code>").and_then(|x| x.1.split_once("</Code>")).map(|x| x.0).unwrap_or("");
    Err(match code {
        "AccessDenied" | "InvalidAccessKeyId" | "SignatureDoesNotMatch" => format!("It refused the access key ({code})"),
        "NoSuchBucket" => "There is no bucket with that name".into(),
        "NoSuchKey" => "The file is not there".into(),
        c if !c.is_empty() && c.len() < 60 && c.chars().all(|c| c.is_ascii_alphanumeric()) => format!("It answered {c} ({})", status.as_u16()),
        _ => format!("It answered with error {}", status.as_u16()),
    })
}

impl AppState {
    fn secret(&self, a: &Account) -> Result<String, String> {
        self.tenants.sealer().open(&a.secret_sealed).map_err(|_| "Its secret key cannot be read. Enter it again.".into())
    }

    /// Keep a new file. `key` is `<company>/<id>.<ext>`, the same on every disk.
    pub async fn put_file(&self, t: &Tenant, key: &str, bytes: &[u8], mime: &str) -> std::io::Result<Place> {
        let size = bytes.len() as i64;
        let control = self.tenants.control();
        // A problem with the list itself must not stop the upload either.
        let accounts = storage::list(control).await.unwrap_or_default();
        for a in storage::order(&accounts, &t.id, size, now_ms()) {
            let put = match self.secret(&a) {
                Ok(s) => call(&a, &s, reqwest::Method::PUT, key, bytes.to_vec(), Some(mime)).await,
                Err(e) => Err(e),
            };
            match put {
                Ok(_) => {
                    if let Err(e) = storage::used(control, &a.id, size).await {
                        tracing::warn!("storage use not counted: {e}");
                    }
                    return Ok(Place { disk: a.id });
                }
                Err(e) => {
                    tracing::warn!("storage account {} failed: {e}", a.label);
                    let _ = storage::failed(control, &a.id, &e).await;
                }
            }
        }
        let full = self.files_dir.join(key);
        if let Some(dir) = full.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::write(&full, bytes).await?;
        Ok(Place { disk: LOCAL.into() })
    }

    pub async fn get_file(&self, disk: &str, key: &str) -> Option<Vec<u8>> {
        if disk == LOCAL {
            return tokio::fs::read(self.files_dir.join(key)).await.ok();
        }
        let a = storage::get(self.tenants.control(), disk).await.ok()?;
        let secret = self.secret(&a).ok()?;
        match call(&a, &secret, reqwest::Method::GET, key, vec![], None).await {
            Ok(b) => Some(b),
            Err(e) => {
                tracing::warn!("file not read from {}: {e}", a.label);
                None
            }
        }
    }

    /// Take back a file whose record could not be saved.
    pub async fn drop_file(&self, disk: &str, key: &str, size: i64) {
        if disk == LOCAL {
            let _ = tokio::fs::remove_file(self.files_dir.join(key)).await;
        } else if let Ok(a) = storage::get(self.tenants.control(), disk).await
            && let Ok(s) = self.secret(&a)
            && call(&a, &s, reqwest::Method::DELETE, key, vec![], None).await.is_ok()
        {
            let _ = storage::used(self.tenants.control(), &a.id, -size).await;
        }
    }

    /// Write, read back and delete a small file.
    pub async fn test_storage(&self, id: &str) -> Result<(), String> {
        let control = self.tenants.control();
        let a = storage::get(control, id).await.map_err(|_| "This account is gone".to_string())?;
        let key = format!("clinicflow-connection-test/{}.txt", clinicflow_domain::new_id());
        let run = async {
            let s = self.secret(&a)?;
            call(&a, &s, reqwest::Method::PUT, &key, b"ClinicFlow".to_vec(), Some("text/plain")).await?;
            let back = call(&a, &s, reqwest::Method::GET, &key, vec![], None).await?;
            call(&a, &s, reqwest::Method::DELETE, &key, vec![], None).await?;
            if back == b"ClinicFlow" { Ok(()) } else { Err("What it gave back is not what was saved".to_string()) }
        };
        let done = run.await;
        let _ = match &done {
            Ok(()) => storage::used(control, id, 0).await,
            Err(e) => storage::failed(control, id, e).await,
        };
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys, bucket and time of Amazon's documentation example; the expected signature was worked out separately
    /// with Python's hmac and hashlib.
    #[test]
    fn signature_is_right() {
        let a = Account {
            id: "a".into(),
            tenant_id: None,
            tenant_name: None,
            label: "S3".into(),
            endpoint: "https://examplebucket.s3.amazonaws.com".into(),
            region: "us-east-1".into(),
            bucket: String::new(),
            prefix: String::new(),
            key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_sealed: String::new(),
            priority: 1,
            cap_bytes: None,
            used_bytes: 0,
            is_on: 1,
            last_error: None,
            failed_at: None,
        };
        let s = sign(&a, "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "GET", "/test.txt", hex::encode(Sha256::digest(b"")), "20130524T000000Z");
        assert!(s.authorization.ends_with("Signature=df548e2ce037944d03f3e68682813b093763996d597cf890ca3d9037fd231eb4"), "{}", s.authorization);
    }

    #[test]
    fn paths_are_encoded() {
        assert_eq!(encode("al-shifa/01 a+b/é.pdf"), "al-shifa/01%20a%2Bb/%C3%A9.pdf");
    }
}
