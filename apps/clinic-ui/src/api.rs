//! Talks to the ClinicFlow API. The sign-in token lives in memory only (never in storage); a reload signs out.

use gloo_net::http::Request;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::cell::RefCell;

thread_local! {
    static TOKEN: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub const SIGNED_OUT: &str = "Please sign in again";

pub fn set_token(t: Option<String>) {
    TOKEN.with(|c| *c.borrow_mut() = t);
}

/// Where the API is. The web app is served by the API itself; the desktop and phone apps use the server
/// saved at sign-in (the clinic hub on the LAN, or the cloud), else this computer's hub.
pub fn base() -> String {
    let w = web_sys::window();
    if let Some(saved) = w.as_ref().and_then(|w| w.local_storage().ok().flatten()).and_then(|s| s.get_item("clinicflow.server").ok().flatten()) {
        return saved.trim_end_matches('/').to_owned();
    }
    let href = w.and_then(|w| w.location().href().ok()).unwrap_or_default();
    if href.starts_with("tauri:") || href.contains("tauri.localhost") { "http://127.0.0.1:7420".into() } else { String::new() }
}

pub fn save_server(url: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let url = url.trim();
        let _ = if url.is_empty() { s.remove_item("clinicflow.server") } else { s.set_item("clinicflow.server", url) };
    }
}

async fn send<T: DeserializeOwned>(method: &str, path: &str, body: Option<Value>) -> Result<T, String> {
    let url = format!("{}/api{path}", base());
    let mut rb = match method {
        "POST" => Request::post(&url),
        "DELETE" => Request::delete(&url),
        _ => Request::get(&url),
    };
    if let Some(t) = TOKEN.with(|c| c.borrow().clone()) {
        rb = rb.header("Authorization", &format!("Bearer {t}"));
    }
    let res = match body {
        Some(b) => rb.json(&b).map_err(|e| e.to_string())?.send().await,
        None => rb.send().await,
    }
    .map_err(|_| "Cannot reach ClinicFlow. Check the internet or the clinic hub, then try again.".to_string())?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if status == 401 {
        return Err(SIGNED_OUT.into());
    }
    if status >= 400 {
        return Err(v["error"]["message"].as_str().unwrap_or("Something went wrong. Please try again.").to_owned());
    }
    serde_json::from_value(v).map_err(|e| format!("Unexpected answer from the server ({e})"))
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    send("GET", path, None).await
}

pub async fn post<T: DeserializeOwned>(path: &str, body: Value) -> Result<T, String> {
    send("POST", path, Some(body)).await
}

pub async fn delete<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    send("DELETE", path, None).await
}

/// `{"data": …}`
#[derive(serde::Deserialize)]
pub struct Data<T> {
    pub data: T,
}

/// Encode a query value.
pub fn q(s: &str) -> String {
    js_sys::encode_uri_component(s).into()
}
