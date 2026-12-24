//! Meta Graph API calls used by ClinicFlow, behind a trait so tests and local runs use [`FakeGraph`].

use async_trait::async_trait;
use clinicflow_domain::whatsapp::AccountNumber;
use serde_json::{Value, json};
use std::sync::Mutex;
use thiserror::Error;

#[derive(Debug, Error, Clone)]
#[error("WhatsApp: {message}")]
pub struct GraphError {
    pub status: u16,
    pub code: Option<i64>,
    pub message: String,
    /// Retrying will not help (bad request, permission, window passed).
    pub permanent: bool,
}

impl GraphError {
    fn from_response(status: u16, body: &Value) -> GraphError {
        let e = &body["error"];
        let message = e["error_user_msg"].as_str().or_else(|| e["message"].as_str()).unwrap_or("request failed").to_owned();
        GraphError { status, code: e["code"].as_i64(), message, permanent: (400..500).contains(&status) && status != 429 }
    }
    fn network(e: reqwest::Error) -> GraphError {
        GraphError { status: 0, code: None, message: format!("cannot reach Meta: {e}"), permanent: false }
    }
}

#[derive(Debug, Clone, Default)]
pub struct NumberDetails {
    pub display_phone_number: String,
    pub verified_name: Option<String>,
    pub quality_rating: Option<String>,
}

pub type GResult<T> = Result<T, GraphError>;

#[async_trait]
pub trait Graph: Send + Sync {
    fn name(&self) -> &'static str;
    async fn exchange_code(&self, code: &str) -> GResult<String>;
    async fn subscribe_app(&self, token: &str, waba_id: &str, override_url: Option<&str>, verify_token: Option<&str>) -> GResult<()>;
    async fn register_number(&self, token: &str, phone_number_id: &str, pin: &str) -> GResult<()>;
    async fn phone_number(&self, token: &str, phone_number_id: &str) -> GResult<NumberDetails>;
    async fn phone_numbers(&self, token: &str, waba_id: &str) -> GResult<Vec<AccountNumber>>;
    /// Coexistence: ask once for contacts (`smb_app_state_sync`) or chat history (`history`).
    async fn request_sync(&self, token: &str, phone_number_id: &str, sync_type: &str) -> GResult<()>;
    /// Send a message body (`{"type":"text",…}`); returns the wamid.
    async fn send(&self, token: &str, phone_number_id: &str, to: &str, message: &Value) -> GResult<String>;
    async fn mark_read(&self, token: &str, phone_number_id: &str, wamid: &str) -> GResult<()>;
    /// Put a file on Meta to send in a message; returns its media id (kept there for 30 days).
    async fn upload(&self, token: &str, phone_number_id: &str, name: &str, mime: &str, bytes: Vec<u8>) -> GResult<String>;
}

/// The real Meta Cloud API, pinned to a Graph version.
pub struct MetaGraph {
    http: reqwest::Client,
    base: String,
    app_id: String,
    app_secret: String,
}

impl MetaGraph {
    pub fn new(graph_url: &str, version: &str, app_id: &str, app_secret: &str) -> MetaGraph {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).user_agent("ClinicFlow/2").build().expect("http client");
        MetaGraph { http, base: format!("{}/{}/", graph_url.trim_end_matches('/'), version), app_id: app_id.into(), app_secret: app_secret.into() }
    }

    async fn call(&self, req: reqwest::RequestBuilder) -> GResult<Value> {
        let res = req.send().await.map_err(GraphError::network)?;
        let status = res.status().as_u16();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if status >= 400 {
            return Err(GraphError::from_response(status, &body));
        }
        Ok(body)
    }

    fn post(&self, token: &str, path: &str, body: &Value) -> reqwest::RequestBuilder {
        self.http.post(format!("{}{path}", self.base)).bearer_auth(token).json(body)
    }

    fn get(&self, token: &str, path: &str) -> reqwest::RequestBuilder {
        self.http.get(format!("{}{path}", self.base)).bearer_auth(token)
    }
}

#[async_trait]
impl Graph for MetaGraph {
    fn name(&self) -> &'static str {
        "meta"
    }

    async fn exchange_code(&self, code: &str) -> GResult<String> {
        let req = self.http.get(format!("{}oauth/access_token", self.base)).query(&[
            ("client_id", self.app_id.as_str()),
            ("client_secret", self.app_secret.as_str()),
            ("code", code),
        ]);
        let v = self.call(req).await?;
        v["access_token"].as_str().map(str::to_owned).ok_or_else(|| GraphError {
            status: 200,
            code: None,
            message: "Meta returned no access token".into(),
            permanent: true,
        })
    }

    async fn subscribe_app(&self, token: &str, waba_id: &str, override_url: Option<&str>, verify_token: Option<&str>) -> GResult<()> {
        let body = match override_url {
            Some(u) => json!({"override_callback_uri": u, "verify_token": verify_token.unwrap_or_default()}),
            None => json!({}),
        };
        self.call(self.post(token, &format!("{waba_id}/subscribed_apps"), &body)).await.map(|_| ())
    }

    async fn register_number(&self, token: &str, phone_number_id: &str, pin: &str) -> GResult<()> {
        self.call(self.post(token, &format!("{phone_number_id}/register"), &json!({"messaging_product": "whatsapp", "pin": pin}))).await.map(|_| ())
    }

    async fn phone_number(&self, token: &str, phone_number_id: &str) -> GResult<NumberDetails> {
        let v = self.call(self.get(token, phone_number_id).query(&[("fields", "display_phone_number,verified_name,quality_rating")])).await?;
        Ok(NumberDetails {
            display_phone_number: v["display_phone_number"].as_str().unwrap_or_default().into(),
            verified_name: v["verified_name"].as_str().map(str::to_owned),
            quality_rating: v["quality_rating"].as_str().map(str::to_owned),
        })
    }

    async fn phone_numbers(&self, token: &str, waba_id: &str) -> GResult<Vec<AccountNumber>> {
        let v =
            self.call(self.get(token, &format!("{waba_id}/phone_numbers")).query(&[("fields", "id,display_phone_number,is_on_biz_app,platform_type")])).await?;
        Ok(v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| AccountNumber {
                id: n["id"].as_str().unwrap_or_default().into(),
                display_phone_number: n["display_phone_number"].as_str().unwrap_or_default().into(),
                is_on_biz_app: n["is_on_biz_app"].as_bool().unwrap_or(false),
            })
            .collect())
    }

    async fn request_sync(&self, token: &str, phone_number_id: &str, sync_type: &str) -> GResult<()> {
        self.call(self.post(token, &format!("{phone_number_id}/smb_app_data"), &json!({"messaging_product": "whatsapp", "sync_type": sync_type})))
            .await
            .map(|_| ())
    }

    async fn send(&self, token: &str, phone_number_id: &str, to: &str, message: &Value) -> GResult<String> {
        let mut body = json!({"messaging_product": "whatsapp", "recipient_type": "individual", "to": to});
        if let (Some(b), Some(m)) = (body.as_object_mut(), message.as_object()) {
            b.extend(m.clone());
        }
        let v = self.call(self.post(token, &format!("{phone_number_id}/messages"), &body)).await?;
        Ok(v["messages"][0]["id"].as_str().unwrap_or_default().to_owned())
    }

    async fn mark_read(&self, token: &str, phone_number_id: &str, wamid: &str) -> GResult<()> {
        self.call(self.post(token, &format!("{phone_number_id}/messages"), &json!({"messaging_product": "whatsapp", "status": "read", "message_id": wamid})))
            .await
            .map(|_| ())
    }

    async fn upload(&self, token: &str, phone_number_id: &str, name: &str, mime: &str, bytes: Vec<u8>) -> GResult<String> {
        let file = reqwest::multipart::Part::bytes(bytes).file_name(name.to_owned()).mime_str(mime).map_err(GraphError::network)?;
        let form = reqwest::multipart::Form::new().text("messaging_product", "whatsapp").text("type", mime.to_owned()).part("file", file);
        let v = self.call(self.http.post(format!("{}{phone_number_id}/media", self.base)).bearer_auth(token).multipart(form)).await?;
        v["id"].as_str().map(str::to_owned).ok_or_else(|| GraphError {
            status: 200,
            code: None,
            message: "Meta did not take the file".into(),
            permanent: false,
        })
    }
}

/// A Meta stand-in that records every call. The account holds one number on the WhatsApp Business app.
#[derive(Default)]
pub struct FakeGraph {
    pub calls: Mutex<Vec<String>>,
    /// Make `request_sync` fail permanently (e.g. the 24-hour window passed).
    pub refuse_sync: bool,
}

impl FakeGraph {
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }
    fn rec(&self, s: String) {
        if let Ok(mut c) = self.calls.lock() {
            c.push(s);
        }
    }
}

#[async_trait]
impl Graph for FakeGraph {
    fn name(&self) -> &'static str {
        "fake"
    }
    async fn exchange_code(&self, code: &str) -> GResult<String> {
        self.rec(format!("exchange_code {code}"));
        if code == "bad" {
            return Err(GraphError { status: 400, code: Some(100), message: "Invalid verification code".into(), permanent: true });
        }
        Ok(format!("token-for-{code}"))
    }
    async fn subscribe_app(&self, _t: &str, waba: &str, o: Option<&str>, _v: Option<&str>) -> GResult<()> {
        self.rec(format!("subscribe_app {waba} {}", o.unwrap_or("-")));
        Ok(())
    }
    async fn register_number(&self, _t: &str, pn: &str, _pin: &str) -> GResult<()> {
        self.rec(format!("register {pn}"));
        Ok(())
    }
    async fn phone_number(&self, _t: &str, pn: &str) -> GResult<NumberDetails> {
        self.rec(format!("phone_number {pn}"));
        Ok(NumberDetails {
            display_phone_number: "+91 95444 46002".into(),
            verified_name: Some("Al Shifa Clinic".into()),
            quality_rating: Some("GREEN".into()),
        })
    }
    async fn phone_numbers(&self, _t: &str, waba: &str) -> GResult<Vec<AccountNumber>> {
        self.rec(format!("phone_numbers {waba}"));
        Ok(vec![
            AccountNumber { id: format!("{waba}-api"), display_phone_number: "+91 90000 00000".into(), is_on_biz_app: false },
            AccountNumber { id: format!("{waba}-app"), display_phone_number: "+91 95444 46002".into(), is_on_biz_app: true },
        ])
    }
    async fn request_sync(&self, _t: &str, pn: &str, sync_type: &str) -> GResult<()> {
        self.rec(format!("request_sync {pn} {sync_type}"));
        if self.refuse_sync {
            return Err(GraphError { status: 400, code: Some(131000), message: "Sync window has passed".into(), permanent: true });
        }
        Ok(())
    }
    async fn send(&self, _t: &str, pn: &str, to: &str, message: &Value) -> GResult<String> {
        self.rec(format!("send {pn} {to} {}", message["type"].as_str().unwrap_or("?")));
        Ok(format!("wamid.fake.{}", clinicflow_domain::new_id()))
    }
    async fn mark_read(&self, _t: &str, _pn: &str, wamid: &str) -> GResult<()> {
        self.rec(format!("mark_read {wamid}"));
        Ok(())
    }
    async fn upload(&self, _t: &str, pn: &str, name: &str, mime: &str, bytes: Vec<u8>) -> GResult<String> {
        self.rec(format!("upload {pn} {name} {mime} pdf={}", bytes.starts_with(b"%PDF-")));
        Ok("media-1".into())
    }
}
