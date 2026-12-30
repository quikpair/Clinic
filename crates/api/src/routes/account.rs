//! Signing in and one's own account (port step 1b): the second step, a forgotten password, devices.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::repo::auth::User;
use clinicflow_store::repo::portal::Phone;
use clinicflow_store::repo::sign_in::{self, SignedIn};
use clinicflow_store::repo::staff_push;
use clinicflow_store::{StoreError, Tenant};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/login/code", post(code))
        .route("/auth/forgot", post(forgot))
        .route("/auth/reset", post(reset))
        .route("/auth/help", post(help))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .route("/me/account", get(account))
        .route("/me/password", post(password))
        .route("/me/two-step/start", post(start))
        .route("/me/two-step/confirm", post(confirm))
        .route("/me/two-step/off", post(off))
        .route("/me/devices/sign-out", post(sign_out))
        .route("/me/notifications", get(notifications).post(choose))
        .route("/me/push", post(push_on).delete(push_off))
}

fn ok(v: Value) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// The address a request came from, as our own proxy (nginx) wrote it. Empty on a clinic PC.
pub(crate) fn from(h: &HeaderMap) -> String {
    h.get("x-real-ip").and_then(|v| v.to_str().ok()).unwrap_or_default().chars().take(64).collect()
}

/// "Chrome on Windows", from what the browser says about itself.
fn device(h: &HeaderMap) -> String {
    let a = h.get(axum::http::header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let first = |list: &[(&str, &'static str)]| list.iter().find(|(k, _)| a.contains(k)).map(|(_, v)| *v);
    let on = first(&[("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("Windows", "Windows"), ("Mac OS", "Mac"), ("Linux", "Linux")]);
    let app = first(&[("Edg", "Edge"), ("Firefox", "Firefox"), ("OPR", "Opera"), ("Chrome", "Chrome"), ("Safari", "Safari")]);
    match (app, on) {
        (Some(a), Some(o)) => format!("{a} on {o}"),
        (None, Some(o)) => format!("ClinicFlow app on {o}"),
        _ => "Unknown device".into(),
    }
}

fn session(t: &Tenant, token: &str, user: &User) -> Value {
    json!({
        "token": format!("{}.{}", t.slug, token),
        "user": user,
        "clinic": {"slug": t.slug, "name": t.name, "modules": t.modules.split(',').map(str::trim).collect::<Vec<_>>()},
    })
}

/// A wrong password never says which part was wrong; "wait" and the rest are said as they are.
pub(crate) fn wrong_or(e: StoreError, wrong: &str) -> ApiError {
    match e {
        StoreError::Invalid(_) | StoreError::NotFound => ApiError::invalid(wrong),
        e => e.into(),
    }
}

const WRONG: &str = "Wrong clinic, email or password";

async fn company(s: &AppState, slug: &str) -> ApiResult<Tenant> {
    let t = s.tenants.by_slug(slug.trim().to_lowercase().as_str()).await.map_err(|_| ApiError::invalid(WRONG))?;
    crate::auth::open_for_staff(&t)?;
    Ok(t)
}

#[derive(Deserialize)]
struct Login {
    /// The clinic's account name (tenant slug).
    clinic: String,
    email: String,
    password: String,
    device_id: Option<String>,
}

async fn login(State(s): State<AppState>, h: HeaderMap, Json(b): Json<Login>) -> ApiResult<Json<Value>> {
    let t = company(&s, &b.clinic).await?;
    let db = s.tenants.db(&t).await?;
    let id = b.device_id.unwrap_or_else(|| "web".into());
    match sign_in::sign_in(&db, &b.email, &b.password, &from(&h), &id, &device(&h)).await.map_err(|e| wrong_or(e, WRONG))? {
        SignedIn::Yes(x) => Ok(Json(session(&t, &x.0, &x.1))),
        SignedIn::Code(ticket) => Ok(Json(json!({"two_step": format!("{}.{ticket}", t.slug)}))),
    }
}

#[derive(Deserialize)]
struct Code {
    ticket: String,
    code: String,
    device_id: Option<String>,
}

async fn code(State(s): State<AppState>, h: HeaderMap, Json(b): Json<Code>) -> ApiResult<Json<Value>> {
    let (slug, ticket) = b.ticket.split_once('.').ok_or_else(|| ApiError::invalid("Sign in again"))?;
    let t = company(&s, slug).await?;
    let db = s.tenants.db(&t).await?;
    let id = b.device_id.unwrap_or_else(|| "web".into());
    let (token, user) = sign_in::finish(&db, s.tenants.sealer(), ticket, &b.code, &id, &device(&h)).await?;
    Ok(Json(session(&t, &token, &user)))
}

#[derive(Deserialize)]
struct Help {
    code: String,
}

/// The link from super admin › Company › Open to help.
async fn help(State(s): State<AppState>, Json(b): Json<Help>) -> ApiResult<Json<Value>> {
    let (t, token, user) = clinicflow_store::help::open(&s.tenants, &b.code).await?;
    Ok(Json(session(&t, &token, &user)))
}

#[derive(Deserialize)]
struct Forgot {
    clinic: String,
    email: String,
}

/// Always the same answer, whether or not the company and the email exist.
async fn forgot(State(s): State<AppState>, Json(b): Json<Forgot>) -> ApiResult<Json<Value>> {
    if !s.whatsapp.can_mail_links() {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            "This server cannot send email. Ask your administrator to set a new password for you.",
        ));
    }
    // Looked up and sent apart from the answer, so the time it takes says nothing either.
    tokio::spawn(async move {
        let done = async {
            let t = company(&s, &b.clinic).await?;
            let db = s.tenants.db(&t).await?;
            if let Some((name, to, code)) = sign_in::forgot(&db, &b.email).await? {
                let link = |base: &str| format!("{base}/reset#{}.{code}", t.slug);
                s.whatsapp
                    .mail_link(&to, "Set a new ClinicFlow password", link, |link| {
                        format!("Hello {name},\n\nOpen this link to set a new password for ClinicFlow ({}):\n\n{link}\n\nIt works once, for an hour. If you did not ask for it, do nothing: your password stays as it is.\n", t.name)
                    })
                    .await;
            }
            Ok::<(), ApiError>(())
        };
        if let Err(e) = done.await {
            tracing::info!(code = e.code, "password email not sent");
        }
    });
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Reset {
    /// `<company>.<code>`, from the link.
    code: String,
    password: String,
}

async fn reset(State(s): State<AppState>, Json(b): Json<Reset>) -> ApiResult<Json<Value>> {
    let (slug, code) = b.code.split_once('.').ok_or_else(|| ApiError::invalid("This link is not complete. Open it from the email again."))?;
    let t = company(&s, slug).await?;
    sign_in::reset(&s.tenants.db(&t).await?, code, &b.password).await?;
    ok(json!({"clinic": t.slug}))
}

async fn logout(a: Auth) -> ApiResult<Json<Value>> {
    clinicflow_store::repo::auth::logout(&a.db, &a.token).await?;
    Ok(Json(json!({"ok": true})))
}

async fn me(a: Auth) -> Json<Value> {
    let mut v = session(&a.tenant, "", &a.user);
    v.as_object_mut().map(|o| o.remove("token"));
    Json(v)
}

async fn account(a: Auth) -> ApiResult<Json<Value>> {
    ok(json!({
        "name": a.user.name,
        "email": a.user.email,
        "two_step": sign_in::two_step_on(&a.db, &a.user.id).await?,
        "devices": sign_in::devices(&a.db, &a.user.id, &a.token).await?,
    }))
}

/// What reaches this person's devices, and whether this device gets anything.
async fn notifications(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    ok(json!({
        "key": s.whatsapp.push_key().await?,
        "this_device": staff_push::is_on(&a.db, &a.token).await?,
        "kinds": staff_push::choices(&a.db, &a.user.id, &a.user.role_list()).await?,
    }))
}

#[derive(Deserialize)]
struct Off {
    off: Vec<String>,
}

async fn choose(a: Auth, Json(b): Json<Off>) -> ApiResult<Json<Value>> {
    staff_push::choose(&a.db, &a.user.id, &b.off).await?;
    ok(json!(true))
}

#[derive(Deserialize)]
struct PushOn {
    #[serde(flatten)]
    phone: Phone,
    #[serde(default)]
    hello: bool,
}

async fn push_on(State(s): State<AppState>, a: Auth, Json(b): Json<PushOn>) -> ApiResult<Json<Value>> {
    clinicflow_notify::push::check(&b.phone)?;
    let phone = Phone { link: "/".into(), ..b.phone };
    if b.hello {
        s.whatsapp.push_hello(&phone, "You will hear about new work here.").await?;
    }
    staff_push::turn_on(&a.db, &a.user.id, &a.token, &phone).await?;
    ok(json!(true))
}

async fn push_off(a: Auth) -> ApiResult<Json<Value>> {
    staff_push::turn_off(&a.db, &a.token).await?;
    ok(json!(true))
}

#[derive(Deserialize)]
struct Change {
    old: String,
    new: String,
}

async fn password(a: Auth, Json(b): Json<Change>) -> ApiResult<Json<Value>> {
    sign_in::change_password(&a.db, &a.user.id, &b.old, &b.new, &a.token).await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

async fn start(State(s): State<AppState>, a: Auth, Json(b): Json<Password>) -> ApiResult<Json<Value>> {
    let set = sign_in::start(&a.db, s.tenants.sealer(), &a.user, &b.password).await?;
    ok(authenticator(&set)?)
}

/// What the authenticator app needs: the key and the QR.
pub(crate) fn authenticator(set: &sign_in::Setup) -> Result<Value, ApiError> {
    let qr = qrcode::QrCode::new(set.link.as_bytes()).map_err(|_| ApiError::invalid("Could not draw the QR"))?;
    let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).build();
    Ok(json!({"key": set.key, "qr": svg}))
}

#[derive(Deserialize)]
struct First {
    code: String,
}

async fn confirm(State(s): State<AppState>, a: Auth, Json(b): Json<First>) -> ApiResult<Json<Value>> {
    ok(json!({"codes": sign_in::confirm(&a.db, s.tenants.sealer(), &a.user.id, &b.code).await?}))
}

async fn off(a: Auth, Json(b): Json<Password>) -> ApiResult<Json<Value>> {
    sign_in::turn_off(&a.db, &a.user.id, &b.password).await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Which {
    /// None: every other device.
    id: Option<String>,
}

async fn sign_out(a: Auth, Json(b): Json<Which>) -> ApiResult<Json<Value>> {
    sign_in::sign_out(&a.db, &a.user.id, &a.token, b.id.as_deref()).await?;
    ok(json!({"ok": true}))
}

/// Super admin sign-in has no company database to count wrong tries in, so they are counted here: 5 in 5 minutes for one
/// email from one address.
static PLATFORM_TRIES: Mutex<Option<HashMap<String, Vec<i64>>>> = Mutex::new(None);

pub(crate) fn platform_wait(email: &str, h: &HeaderMap, wrong: bool) -> bool {
    let now = clinicflow_store::now_ms();
    let mut l = PLATFORM_TRIES.lock().unwrap_or_else(|e| e.into_inner());
    let map = l.get_or_insert_default();
    map.retain(|_, v| {
        v.retain(|t| *t > now - 5 * 60_000);
        !v.is_empty()
    });
    let key = format!("{}|{}", email.trim().to_lowercase(), from(h));
    if wrong {
        map.entry(key.clone()).or_default().push(now);
    }
    map.get(&key).is_some_and(|v| v.len() >= 5)
}

/// Phone codes cost money and reach real people, so one address may ask for only so many an hour. Generous, since many
/// phones on a mobile network or a clinic's Wi-Fi share an address; each number has its own limit of 5 as well.
static CODES_ASKED: Mutex<Option<HashMap<String, Vec<i64>>>> = Mutex::new(None);
const CODES_AN_HOUR: usize = 60;

pub(crate) fn may_ask_code(h: &HeaderMap) -> Result<(), ApiError> {
    let at = from(h);
    // No address on a clinic PC: only people inside the clinic reach it.
    if at.is_empty() {
        return Ok(());
    }
    let now = clinicflow_store::now_ms();
    let mut l = CODES_ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let map = l.get_or_insert_default();
    map.retain(|_, v| {
        v.retain(|t| *t > now - 3_600_000);
        !v.is_empty()
    });
    let asked = map.entry(at).or_default();
    if asked.len() >= CODES_AN_HOUR {
        return Err(ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "too_many",
            "Too many codes asked from here. Try again in an hour, or call the clinic.",
        ));
    }
    asked.push(now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_devices() {
        let d = |a: &str| {
            let mut h = HeaderMap::new();
            h.insert("user-agent", a.parse().unwrap());
            device(&h)
        };
        assert_eq!(d("Mozilla/5.0 (Windows NT 10.0) AppleWebKit/537.36 Chrome/140 Safari/537.36 Edg/140"), "Edge on Windows");
        assert_eq!(d("Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) Version/19 Safari/604.1"), "Safari on iPhone");
        assert_eq!(d("curl/8"), "Unknown device");
    }

    #[test]
    fn super_admin_waits() {
        let h = HeaderMap::new();
        for i in 1..=5 {
            assert_eq!(platform_wait("a@b", &h, true), i == 5);
        }
        assert!(platform_wait("A@b ", &h, false));
        assert!(!platform_wait("c@b", &h, false));
    }

    #[test]
    fn codes_from_one_address() {
        let h = |ip: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-real-ip", ip.parse().unwrap());
            h
        };
        for _ in 0..CODES_AN_HOUR {
            assert!(may_ask_code(&h("203.0.113.7")).is_ok());
        }
        assert_eq!(may_ask_code(&h("203.0.113.7")).unwrap_err().status, axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert!(may_ask_code(&h("203.0.113.8")).is_ok());
        assert!(may_ask_code(&HeaderMap::new()).is_ok());
    }
}
