//! SMS and email for patients WhatsApp does not reach (today's channels, port step 8e). SMS goes through MSG91's Flow
//! API with one DLT-approved template per kind of message; email through the server's SMTP account.

use async_trait::async_trait;
use lettre::message::{Mailbox, Message};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct Failed {
    pub message: String,
    /// Trying again will not help.
    pub permanent: bool,
}

type Sent = Result<(), Failed>;

#[async_trait]
pub trait Sms: Send + Sync {
    /// Is there an approved text for this kind (`otp`, `appointments`, `queue`, `reports`, `billing`)?
    fn ready(&self, kind: &str) -> bool;
    /// `vars`: name, clinic, detail, link, code.
    async fn send(&self, to: &str, kind: &str, vars: &[(&str, &str)]) -> Sent;
}

#[async_trait]
pub trait Mail: Send + Sync {
    /// `from`: the clinic's name, shown as the sender.
    async fn send(&self, to: &str, from: &str, subject: &str, body: &str) -> Sent;
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

pub struct Msg91 {
    http: reqwest::Client,
    base: String,
    key: String,
    templates: HashMap<&'static str, String>,
}

impl Msg91 {
    /// The same names as today's app. None: SMS is not set up on this server.
    pub fn from_env() -> Option<Msg91> {
        let key = env("MSG91_AUTH_KEY")?;
        let names = [
            ("otp", "MSG91_TEMPLATE_OTP"),
            ("appointments", "MSG91_TEMPLATE_APPOINTMENTS"),
            ("queue", "MSG91_TEMPLATE_QUEUE"),
            ("reports", "MSG91_TEMPLATE_REPORTS"),
            ("billing", "MSG91_TEMPLATE_BILLING"),
        ];
        let templates: HashMap<_, _> = names.into_iter().filter_map(|(kind, name)| Some((kind, env(name)?))).collect();
        Some(Msg91::new(&env("MSG91_BASE_URL").unwrap_or_else(|| "https://control.msg91.com/api/v5".into()), &key, templates))
    }

    pub fn new(base: &str, key: &str, templates: HashMap<&'static str, String>) -> Msg91 {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).user_agent("ClinicFlow/2").build().expect("http client");
        Msg91 { http, base: base.trim_end_matches('/').into(), key: key.into(), templates }
    }
}

#[async_trait]
impl Sms for Msg91 {
    fn ready(&self, kind: &str) -> bool {
        self.templates.contains_key(kind)
    }

    async fn send(&self, to: &str, kind: &str, vars: &[(&str, &str)]) -> Sent {
        let Some(template) = self.templates.get(kind) else {
            return Err(Failed { message: "No approved SMS for this".into(), permanent: true });
        };
        let mut person = Map::new();
        person.insert("mobiles".into(), json!(to.trim_start_matches('+')));
        person.extend(vars.iter().map(|(k, v)| ((*k).to_owned(), json!(v))));
        let body = json!({"template_id": template, "short_url": "0", "recipients": [person]});
        // The error text never carries the address or the key.
        let away = |_: reqwest::Error| Failed { message: "Cannot reach the SMS service".into(), permanent: false };
        let res = self.http.post(format!("{}/flow/", self.base)).header("authkey", &self.key).json(&body).send().await.map_err(away)?;
        let status = res.status().as_u16();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if status < 400 && v["type"] != "error" {
            return Ok(());
        }
        let why: String = v["message"].as_str().unwrap_or("no reason given").chars().take(200).collect();
        Err(Failed { message: format!("SMS refused: {why}"), permanent: status < 500 && status != 429 })
    }
}

pub struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: lettre::Address,
}

impl Smtp {
    /// MAIL_HOST, MAIL_PORT, MAIL_USERNAME, MAIL_PASSWORD, MAIL_FROM_ADDRESS, as in today's app. None: no email.
    pub fn from_env() -> Option<Smtp> {
        let host = env("MAIL_HOST")?;
        let from = match env("MAIL_FROM_ADDRESS")?.parse() {
            Ok(a) => a,
            Err(_) => {
                tracing::warn!("MAIL_FROM_ADDRESS is not an email address: email is off");
                return None;
            }
        };
        let port: u16 = env("MAIL_PORT").and_then(|p| p.parse().ok()).unwrap_or(587);
        // 465 is encrypted from the first byte; the others must switch to encryption before signing in.
        let relay = if port == 465 { AsyncSmtpTransport::<Tokio1Executor>::relay(&host) } else { AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host) };
        let mut b = match relay {
            Ok(b) => b.port(port).timeout(Some(std::time::Duration::from_secs(15))),
            Err(_) => {
                tracing::warn!("MAIL_HOST cannot be used: email is off");
                return None;
            }
        };
        if let (Some(u), Some(p)) = (env("MAIL_USERNAME"), env("MAIL_PASSWORD")) {
            b = b.credentials(Credentials::new(u, p));
        }
        Some(Smtp { transport: b.build(), from })
    }
}

#[async_trait]
impl Mail for Smtp {
    async fn send(&self, to: &str, from: &str, subject: &str, body: &str) -> Sent {
        let bad = |m: &str| Failed { message: m.into(), permanent: true };
        let message = Message::builder()
            .from(Mailbox::new(Some(from.to_owned()), self.from.clone()))
            .to(to.parse().map_err(|_| bad("The email address is not right"))?)
            .subject(subject)
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .body(body.to_owned())
            .map_err(|_| bad("The email could not be written"))?;
        match self.transport.send(message).await {
            Ok(_) => Ok(()),
            Err(e) if e.is_permanent() => Err(bad("The mail server refused it")),
            Err(e) => {
                tracing::warn!(error = %e, "email not sent");
                Err(Failed { message: "Cannot reach the mail server".into(), permanent: false })
            }
        }
    }
}

/// Records what would be sent, for tests.
#[derive(Default)]
pub struct FakeReach {
    pub sent: Mutex<Vec<String>>,
}

impl FakeReach {
    pub fn sent(&self) -> Vec<String> {
        self.sent.lock().map(|s| s.clone()).unwrap_or_default()
    }
    fn rec(&self, s: String) -> Sent {
        if let Ok(mut v) = self.sent.lock() {
            v.push(s);
        }
        Ok(())
    }
}

#[async_trait]
impl Sms for FakeReach {
    fn ready(&self, _: &str) -> bool {
        true
    }
    async fn send(&self, to: &str, kind: &str, vars: &[(&str, &str)]) -> Sent {
        let v: Vec<&str> = vars.iter().map(|(_, v)| *v).collect();
        self.rec(format!("sms {to} {kind} {}", v.join("|")))
    }
}

#[async_trait]
impl Mail for FakeReach {
    async fn send(&self, to: &str, from: &str, subject: &str, body: &str) -> Sent {
        self.rec(format!("mail {to} {from} {subject} {body}"))
    }
}
