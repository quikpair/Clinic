//! Talks to the ClinicFlow API. The staff and super admin sign-in is kept for this tab only: a refresh stays signed in,
//! closing the tab ends it here, and Sign out ends it on the server too.

use gloo_net::http::Request;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::cell::RefCell;

thread_local! {
    static TOKEN: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub const SIGNED_OUT: &str = "Please sign in again";
/// A phone code (online booking, kiosk) older than 30 minutes.
pub const CODE_EXPIRED: &str = "Please enter your mobile number again";

pub fn set_token(t: Option<String>) {
    if let Some((s, slot)) = tab_slot() {
        let _ = match &t {
            Some(t) => s.set_item(&slot, t),
            None => s.remove_item(&slot),
        };
        if t.is_none() {
            let _ = s.remove_item(&format!("{slot}.page"));
        }
    }
    TOKEN.with(|c| *c.borrow_mut() = t);
}

/// Where this tab keeps its sign-in. Each app has its own, so super admin and a clinic never take each other's. Pages
/// that sign in once for a single answer (`/connect`) keep nothing, and the patient portal keeps its own.
fn tab_slot() -> Option<(web_sys::Storage, String)> {
    let w = web_sys::window()?;
    let path = w.location().pathname().ok()?;
    let app = match path.as_str() {
        "/" | "/index.html" => "clinic",
        "/help" => "help",
        p if p == "/platform" || p.starts_with("/platform/") => "platform",
        _ => return None,
    };
    Some((w.session_storage().ok().flatten()?, format!("clinicflow.sign-in.{app}")))
}

/// After a refresh: take up this tab's sign-in again. False when there is none.
pub fn resume() -> bool {
    let kept = tab_slot().and_then(|(s, slot)| s.get_item(&slot).ok().flatten()).filter(|t| !t.is_empty());
    let found = kept.is_some();
    TOKEN.with(|c| *c.borrow_mut() = kept);
    found
}

/// The page that was open in this tab, so a refresh comes back to it.
pub fn last_page() -> Option<String> {
    tab_slot().and_then(|(s, slot)| s.get_item(&format!("{slot}.page")).ok().flatten())
}

pub fn keep_page(name: &str) {
    if let Some((s, slot)) = tab_slot() {
        let _ = s.set_item(&format!("{slot}.page"), name);
    }
}

/// The signed-in company's account name (the token is `<slug>.<secret>`).
pub fn tenant_slug() -> Option<String> {
    TOKEN.with(|c| c.borrow().as_deref().and_then(|t| t.split_once('.')).map(|(s, _)| s.to_owned()))
}

/// The company's online booking page for patients.
pub fn booking_link() -> String {
    let b = base();
    let origin = if b.is_empty() { web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default() } else { b };
    format!("{origin}/book/{}", tenant_slug().unwrap_or_default())
}

/// The company's patient portal.
pub fn portal_link() -> String {
    booking_link().replacen("/book/", "/p/", 1)
}

/// ClinicFlow online, for the phone app (another address: set CLINICFLOW_CLOUD_URL when building it).
const CLOUD: &str = match option_env!("CLINICFLOW_CLOUD_URL") {
    Some(url) => url,
    None => "https://clinic.quikpair.com",
};

fn href() -> String {
    web_sys::window().and_then(|w| w.location().href().ok()).unwrap_or_default()
}

fn in_app() -> bool {
    let href = href();
    href.starts_with("tauri:") || href.contains("tauri.localhost")
}

/// The Android or iOS app: it has no server of its own, unlike the desktop app.
pub fn in_phone_app() -> bool {
    let nav = js_sys::Reflect::get(&js_sys::global(), &"navigator".into()).ok();
    let agent = nav.and_then(|n| js_sys::Reflect::get(&n, &"userAgent".into()).ok()).and_then(|v| v.as_string()).unwrap_or_default();
    in_app() && ["Android", "iPhone", "iPad"].iter().any(|p| agent.contains(p))
}

/// The Windows or Mac app, which has a server on this computer.
pub fn in_desktop_app() -> bool {
    in_app() && !in_phone_app()
}

/// Ask this computer's own server, whichever one is chosen.
pub async fn own_get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let r = Request::get(&format!("{}/api{path}", default_base())).send().await.map_err(|_| "ClinicFlow on this PC does not answer".to_owned())?;
    r.json().await.map_err(|_| "ClinicFlow on this PC does not answer".to_owned())
}

/// The server when none was chosen: the web app is served by the API itself, the desktop app has its own server, and
/// the phone app uses ClinicFlow online.
fn default_base() -> &'static str {
    if in_phone_app() {
        CLOUD
    } else if in_app() {
        "http://127.0.0.1:7420"
    } else {
        ""
    }
}

/// Where the API is: the server chosen at sign-in (the clinic hub on the network), else the default.
pub fn base() -> String {
    let saved = web_sys::window().and_then(|w| w.local_storage().ok().flatten()).and_then(|s| s.get_item("clinicflow.server").ok().flatten());
    saved.map(|s| s.trim_end_matches('/').to_owned()).unwrap_or_else(|| default_base().to_owned())
}

/// Empty or the default address keeps no choice, so the app follows the default if that ever moves.
pub fn save_server(url: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let url = url.trim().trim_end_matches('/');
        let _ = if url.is_empty() || url == default_base() { s.remove_item("clinicflow.server") } else { s.set_item("clinicflow.server", url) };
    }
}

async fn send<T: DeserializeOwned>(method: &str, path: &str, body: Option<Value>) -> Result<T, String> {
    send_as(method, path, body, false).await
}

/// One key per kind of screen (`/tv`, `/kiosk`), so opening the wrong one never forgets the other.
fn device_slot() -> String {
    let path = web_sys::window().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
    format!("clinicflow.device.{}", path.trim_matches('/'))
}

/// A paired TV or kiosk keeps its key (`<company>.<secret>`) in this browser; Remove in Settings › Devices stops it.
pub fn device_key() -> Option<String> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten()).and_then(|s| s.get_item(&device_slot()).ok().flatten()).filter(|k| !k.is_empty())
}

pub fn set_device_key(k: Option<&str>) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = match k {
            Some(k) => s.set_item(&device_slot(), k),
            None => s.remove_item(&device_slot()),
        };
    }
}

pub async fn device_get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    send_as("GET", path, None, true).await
}

pub async fn device_post<T: DeserializeOwned>(path: &str, body: Value) -> Result<T, String> {
    send_as("POST", path, Some(body), true).await
}

/// The device lost its pairing (removed or re-coded in Settings › Devices).
pub const UNPAIRED: &str = "This screen is not paired. Pair it again in Settings › Devices.";

async fn send_as<T: DeserializeOwned>(method: &str, path: &str, body: Option<Value>, device: bool) -> Result<T, String> {
    let url = format!("{}/api{path}", base());
    let mut rb = match method {
        "POST" => Request::post(&url),
        "DELETE" => Request::delete(&url),
        _ => Request::get(&url),
    };
    if device {
        if let Some(k) = device_key() {
            rb = rb.header("X-Device-Key", &k);
        }
    } else if let Some(t) = TOKEN.with(|c| c.borrow().clone()) {
        rb = rb.header("Authorization", &format!("Bearer {t}"));
    }
    let res = match body {
        Some(b) => rb.json(&b).map_err(|e| e.to_string())?.send().await,
        None => rb.send().await,
    }
    .map_err(|_| "Cannot reach ClinicFlow. Check the internet or the clinic hub, then try again.".to_string())?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if status == 401 && device {
        return Err(UNPAIRED.into());
    }
    if status == 401 && v["error"]["code"] == "code_expired" {
        return Err(CODE_EXPIRED.into());
    }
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

/// Send a file as the request body (patient documents). `path` carries the other fields as a query.
pub async fn upload<T: DeserializeOwned>(path: &str, file: &web_sys::File) -> Result<T, String> {
    upload_with(path, file, None).await
}

/// [`upload`], with one more header.
pub async fn upload_with<T: DeserializeOwned>(path: &str, file: &web_sys::File, header: Option<(&str, &str)>) -> Result<T, String> {
    let url = format!("{}/api{path}", base());
    let mut rb = Request::post(&url).header("Content-Type", &Some(file.type_()).filter(|t| !t.is_empty()).unwrap_or_else(|| "application/octet-stream".into()));
    if let Some(t) = TOKEN.with(|c| c.borrow().clone()) {
        rb = rb.header("Authorization", &format!("Bearer {t}"));
    }
    if let Some((k, v)) = header {
        rb = rb.header(k, v);
    }
    let blob: &wasm_bindgen::JsValue = file.as_ref();
    let res = rb
        .body(blob.clone())
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|_| "Cannot reach ClinicFlow. Check the internet or the clinic hub, then try again.".to_string())?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if status == 401 {
        return Err(SIGNED_OUT.into());
    }
    if status >= 400 {
        return Err(v["error"]["message"].as_str().unwrap_or("Could not upload. Please try again.").to_owned());
    }
    serde_json::from_value(v).map_err(|e| format!("Unexpected answer from the server ({e})"))
}

/// Download a file the API just made, by its one-time address.
pub fn fetch_file(url: &str) {
    if let Some(w) = web_sys::window() {
        // The answer is a file to save, so the page itself stays.
        let _ = w.location().assign(&format!("{}{url}", base()));
    }
}

/// Open an address from the API (a private document link) in a new tab.
pub fn open(url: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.open_with_url_and_target(&format!("{}{url}", base()), "_blank");
    }
}
