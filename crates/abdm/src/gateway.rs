//! ABDM's gateway (HIE-CM, V3) as a Health Information Provider uses it, behind a trait: the real one over HTTP, and a
//! stand-in for the demo and the tests. Paths follow today's app; check them again when ABDM's sandbox is available.

use crate::token;
use async_trait::async_trait;
use clinicflow_domain::{fhir::instant, new_id};
use clinicflow_store::now_ms;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Creds {
    pub environment: String,
    pub client_id: String,
    pub secret: String,
}

/// Who an ABHA belongs to, as ABDM has it.
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Profile {
    pub number: Option<String>,
    pub address: String,
    pub name: String,
    pub gender: Option<String>,
    pub year_of_birth: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct CareContext {
    pub reference: String,
    pub display: String,
}

/// The facility a request is made for, and the id its answer will carry.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub hip_id: &'a str,
    pub request_id: &'a str,
}

pub type Result<T, E = String> = std::result::Result<T, E>;

#[async_trait]
pub trait Gateway: Send + Sync {
    /// Nothing leaves this server.
    fn practice(&self) -> bool {
        false
    }
    /// Sign in with the company's client id and secret.
    async fn sign_in(&self, c: &Creds) -> Result<()>;
    /// `None`: ABDM does not know this ABHA.
    async fn find(&self, c: &Creds, abha: &str) -> Result<Option<Profile>>;
    /// Ask for a link token. ABDM usually answers on the callback address; a token given at once is returned.
    async fn link_token(&self, c: &Creds, hip_id: &str, request_id: &str, who: &Profile) -> Result<Option<String>>;
    /// Offer visits to an ABHA. `true`: already confirmed (otherwise the answer comes on the callback address).
    async fn link(&self, c: &Creds, at: At<'_>, link_token: &str, who: &Profile, mrn: &str, visits: &[CareContext]) -> Result<bool>;
    /// Answer or report on a call: `consent-on-notify`, `hi-on-request`, `hi-notify`.
    async fn tell(&self, c: &Creds, operation: &str, body: Value) -> Result<()>;
    /// Send an encrypted record to whoever asked.
    async fn push(&self, url: &str, body: &Value) -> Result<()>;
    /// The token on a call to us is ABDM's own.
    async fn genuine(&self, environment: &str, bearer: &str) -> bool;
}

// ---------------------------------------------------------------- the real one

pub struct Http {
    http: reqwest::Client,
    sandbox: String,
    production: String,
    /// Sign-ins by environment and client id, with when to renew them.
    sessions: Mutex<HashMap<(String, String), (String, i64)>>,
    /// Published keys by environment, with when they were read.
    certs: Mutex<HashMap<String, (Vec<Value>, i64)>>,
}

impl Default for Http {
    fn default() -> Http {
        let at = |k: &str, or: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| or.into()).trim_end_matches('/').to_owned();
        Http {
            http: reqwest::Client::builder().timeout(Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none()).build().expect("http client"),
            sandbox: at("ABDM_SANDBOX_URL", "https://dev.abdm.gov.in"),
            production: at("ABDM_PRODUCTION_URL", "https://live.abdm.gov.in"),
            sessions: Mutex::default(),
            certs: Mutex::default(),
        }
    }
}

/// An address on the open internet: a call must not make this server reach inside its own network.
fn outside(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1])))
        }
        std::net::IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(v4) => outside(v4.into()),
            None => (v.segments()[0] & 0xe000) == 0x2000,
        },
    }
}

impl Http {
    fn base(&self, environment: &str) -> &str {
        if environment == "production" { &self.production } else { &self.sandbox }
    }

    async fn send(&self, c: &Creds, path: &str, bearer: Option<&str>, headers: &[(&str, &str)], body: &Value) -> Result<(u16, Value)> {
        let fresh = new_id();
        let mut r = self.http.post(format!("{}{path}", self.base(&c.environment))).json(body).header("TIMESTAMP", instant(now_ms()));
        r = r.header("X-CM-ID", if c.environment == "production" { "abdm" } else { "sbx" });
        if !headers.iter().any(|(k, _)| *k == "REQUEST-ID") {
            r = r.header("REQUEST-ID", fresh);
        }
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        if let Some(t) = bearer {
            r = r.bearer_auth(t);
        }
        let answer = r.send().await.map_err(|e| format!("ABDM could not be reached: {}", e.without_url()))?;
        let status = answer.status().as_u16();
        Ok((status, answer.json().await.unwrap_or(Value::Null)))
    }

    fn refused(status: u16, v: &Value) -> String {
        let why = v["error"]["message"].as_str().or(v["message"].as_str()).unwrap_or("no reason given");
        format!("ABDM answered {status}: {}", why.chars().take(300).collect::<String>())
    }

    async fn session(&self, c: &Creds, renew: bool) -> Result<String> {
        let key = (c.environment.clone(), c.client_id.clone());
        if !renew
            && let Some((t, until)) = self.sessions.lock().unwrap().get(&key).cloned()
            && until > now_ms()
        {
            return Ok(t);
        }
        let body = json!({"clientId": c.client_id, "clientSecret": c.secret, "grantType": "client_credentials"});
        let (status, v) = self.send(c, "/api/hiecm/gateway/v3/sessions", None, &[], &body).await?;
        let t = v["accessToken"].as_str().filter(|_| (200..300).contains(&status)).ok_or_else(|| Self::refused(status, &v))?.to_owned();
        let seconds = v["expiresIn"].as_i64().unwrap_or(900).clamp(60, 1800);
        self.sessions.lock().unwrap().insert(key, (t.clone(), now_ms() + (seconds - 30) * 1000));
        Ok(t)
    }

    /// A signed-in call; signs in again once when the session has ended.
    async fn call(&self, c: &Creds, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<(u16, Value)> {
        let t = self.session(c, false).await?;
        let first = self.send(c, path, Some(&t), headers, body).await?;
        if first.0 != 401 {
            return Ok(first);
        }
        let t = self.session(c, true).await?;
        self.send(c, path, Some(&t), headers, body).await
    }

    fn fine((status, v): (u16, Value)) -> Result<Value> {
        if (200..300).contains(&status) { Ok(v) } else { Err(Self::refused(status, &v)) }
    }

    async fn keys(&self, environment: &str) -> Vec<Value> {
        let url = format!("{}/api/hiecm/gateway/v3/certs", self.base(environment));
        let read = async { self.http.get(url).send().await?.error_for_status()?.json::<Value>().await };
        match read.await {
            Ok(v) => v["keys"].as_array().cloned().unwrap_or_default(),
            Err(e) => {
                tracing::warn!(error = %e.without_url(), "ABDM's keys could not be read");
                vec![]
            }
        }
    }
}

fn person(who: &Profile) -> Value {
    json!({
        "abhaNumber": who.number.as_deref().and_then(|n| n.replace('-', "").parse::<i64>().ok()), "abhaAddress": who.address, "name": who.name,
        "gender": who.gender.as_deref().and_then(|g| g.chars().next()).map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_else(|| "O".into()),
        "yearOfBirth": who.year_of_birth,
    })
}

#[async_trait]
impl Gateway for Http {
    async fn sign_in(&self, c: &Creds) -> Result<()> {
        self.session(c, true).await.map(|_| ())
    }

    async fn find(&self, c: &Creds, abha: &str) -> Result<Option<Profile>> {
        let answer = self.call(c, "/api/hiecm/v3/patient/profile/search", &[], &json!({"abhaAddress": abha})).await?;
        if answer.0 == 404 {
            return Ok(None);
        }
        let v = Self::fine(answer)?;
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(String::from);
        Ok(Some(Profile {
            number: text("abhaNumber"),
            address: text("abhaAddress").ok_or("ABDM's answer has no ABHA address")?,
            name: text("name").unwrap_or_default(),
            gender: text("gender"),
            year_of_birth: v["yearOfBirth"].as_i64().or_else(|| v["yearOfBirth"].as_str()?.parse().ok()),
        }))
    }

    async fn link_token(&self, c: &Creds, hip_id: &str, request_id: &str, who: &Profile) -> Result<Option<String>> {
        let v = Self::fine(self.call(c, "/api/hiecm/v3/token/generate-token", &[("X-HIP-ID", hip_id), ("REQUEST-ID", request_id)], &person(who)).await?)?;
        Ok(v["linkToken"].as_str().map(String::from))
    }

    async fn link(&self, c: &Creds, at: At<'_>, link_token: &str, who: &Profile, mrn: &str, visits: &[CareContext]) -> Result<bool> {
        let body = json!({"abhaNumber": who.number, "abhaAddress": who.address, "patient": [{
            "referenceNumber": mrn, "display": who.name, "hiType": "OPConsultation", "count": visits.len(),
            "careContexts": visits.iter().map(|v| json!({"referenceNumber": v.reference, "display": v.display})).collect::<Vec<_>>(),
        }]});
        let headers = [("X-HIP-ID", at.hip_id), ("X-LINK-TOKEN", link_token), ("REQUEST-ID", at.request_id)];
        Self::fine(self.call(c, "/api/hiecm/hip/v3/link/carecontext", &headers, &body).await?).map(|_| false)
    }

    async fn tell(&self, c: &Creds, operation: &str, body: Value) -> Result<()> {
        let path = match operation {
            "consent-on-notify" => "/api/hiecm/consent/v3/request/hip/on-notify",
            "hi-on-request" => "/api/hiecm/data-flow/v3/health-information/hip/on-request",
            "hi-notify" => "/api/hiecm/data-flow/v3/health-information/notify",
            other => return Err(format!("unknown ABDM call {other}")),
        };
        Self::fine(self.call(c, path, &[], &body).await?).map(|_| ())
    }

    async fn push(&self, url: &str, body: &Value) -> Result<()> {
        const NO: &str = "The address to send records to is not a safe one";
        let u = reqwest::Url::parse(url).map_err(|_| NO)?;
        let host = u.host_str().filter(|_| u.scheme() == "https" && u.username().is_empty()).ok_or(NO)?.trim_matches(['[', ']']).to_owned();
        let port = u.port_or_known_default().unwrap_or(443);
        let found: Vec<_> = tokio::net::lookup_host((host.as_str(), port)).await.map_err(|_| "The requester's address was not found")?.collect();
        if found.is_empty() || !found.iter().all(|a| outside(a.ip())) {
            return Err(NO.into());
        }
        // Call the address that was checked, not one looked up again.
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).redirect(reqwest::redirect::Policy::none()).resolve_to_addrs(&host, &found);
        let r = http
            .build()
            .map_err(|e| e.to_string())?
            .post(u)
            .json(body)
            .send()
            .await
            .map_err(|e| format!("The requester could not be reached: {}", e.without_url()))?;
        if r.status().is_success() { Ok(()) } else { Err(format!("The requester answered {}", r.status().as_u16())) }
    }

    async fn genuine(&self, environment: &str, bearer: &str) -> bool {
        let (had, at) = self.certs.lock().unwrap().get(environment).cloned().unwrap_or_default();
        let age = now_ms() - at;
        let known = token::key_id(bearer).is_none_or(|k| had.iter().any(|h| h["kid"].as_str() == Some(&k)));
        // Read again every hour, and for a key we have not seen, at most once a minute.
        if age < 60_000 || (age < 3_600_000 && known) {
            return token::valid(bearer, &had, now_ms() / 1000);
        }
        let keys = self.keys(environment).await;
        let keys = if keys.is_empty() { had } else { keys };
        self.certs.lock().unwrap().insert(environment.into(), (keys.clone(), now_ms()));
        token::valid(bearer, &keys, now_ms() / 1000)
    }
}

// ---------------------------------------------------------------- the stand-in

/// Answers like ABDM would without reaching it, and remembers what it was told. An address like `asha.nair@sbx` belongs
/// to "Asha Nair"; `unknown@sbx` to nobody.
#[derive(Default)]
pub struct Fake {
    calls: Mutex<Vec<(String, Value)>>,
    pub profiles: Mutex<HashMap<String, Profile>>,
    /// Answers to link requests come later, as with the real one.
    pub later: std::sync::atomic::AtomicBool,
    /// Refuse the next calls with this.
    pub broken: Mutex<Option<String>>,
    /// The token its calls to us carry. None: no call is taken.
    pub callback_token: Option<String>,
}

impl Fake {
    pub fn from_env() -> Fake {
        Fake { callback_token: std::env::var("ABDM_FAKE_CALLBACK_TOKEN").ok().filter(|t| t.len() >= 16), ..Default::default() }
    }
    /// One that takes calls carrying this token.
    pub fn taking(token: &str) -> Fake {
        Fake { callback_token: Some(token.into()), ..Default::default() }
    }
    pub fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    fn note(&self, operation: &str, body: Value) -> Result<()> {
        let mut c = self.calls.lock().unwrap();
        if c.len() >= 200 {
            c.remove(0);
        }
        c.push((operation.into(), body));
        self.broken.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}

#[async_trait]
impl Gateway for Fake {
    fn practice(&self) -> bool {
        true
    }
    async fn sign_in(&self, c: &Creds) -> Result<()> {
        self.note("session", json!({"client_id": c.client_id}))
    }
    async fn find(&self, _: &Creds, abha: &str) -> Result<Option<Profile>> {
        self.note("find", json!(abha))?;
        if let Some(p) = self.profiles.lock().unwrap().get(abha) {
            return Ok(Some(p.clone()));
        }
        if abha.starts_with("unknown@") {
            return Ok(None);
        }
        let Some((name, _)) = abha.split_once('@') else {
            return Ok(Some(Profile { number: Some(abha.into()), address: format!("patient{}@sbx", &abha[abha.len() - 4..]), ..Default::default() }));
        };
        let title = |w: &str| w[..1].to_uppercase() + &w[1..];
        let name =
            if name.contains('.') { name.split('.').filter(|w| w.is_ascii() && !w.is_empty()).map(title).collect::<Vec<_>>().join(" ") } else { String::new() };
        Ok(Some(Profile { address: abha.into(), name, ..Default::default() }))
    }
    async fn link_token(&self, _: &Creds, hip_id: &str, request_id: &str, who: &Profile) -> Result<Option<String>> {
        self.note("link-token", json!({"hip_id": hip_id, "request_id": request_id, "who": who}))?;
        Ok((!self.later.load(std::sync::atomic::Ordering::Relaxed)).then(|| "practice".into()))
    }
    async fn link(&self, _: &Creds, at: At<'_>, link_token: &str, who: &Profile, mrn: &str, visits: &[CareContext]) -> Result<bool> {
        let refs: Vec<_> = visits.iter().map(|v| &v.reference).collect();
        self.note("link", json!({"hip_id": at.hip_id, "request_id": at.request_id, "token": link_token, "who": who, "mrn": mrn, "visits": refs}))?;
        Ok(!self.later.load(std::sync::atomic::Ordering::Relaxed))
    }
    async fn tell(&self, _: &Creds, operation: &str, body: Value) -> Result<()> {
        self.note(operation, body)
    }
    async fn push(&self, url: &str, body: &Value) -> Result<()> {
        self.note("push", json!({"url": url, "body": body}))
    }
    async fn genuine(&self, _: &str, bearer: &str) -> bool {
        self.callback_token.as_deref().is_some_and(|t| {
            ring::digest::digest(&ring::digest::SHA256, t.as_bytes()).as_ref() == ring::digest::digest(&ring::digest::SHA256, bearer.as_bytes()).as_ref()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_only_go_outside() {
        for ip in ["127.0.0.1", "10.0.0.5", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::ffff:10.0.0.1"] {
            assert!(!outside(ip.parse().unwrap()), "{ip}");
        }
        assert!(outside("8.8.8.8".parse().unwrap()) && outside("2606:4700::1111".parse().unwrap()));
        let h = Http::default();
        for url in ["http://example.com/x", "https://127.0.0.1/x", "https://[::1]/x", "https://localhost/x", "file:///etc/passwd", "", "https://me@8.8.8.8/x"] {
            assert!(h.push(url, &json!({})).await.unwrap_err().contains("safe"), "{url}");
        }
    }
}
