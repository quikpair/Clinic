//! Patient portal API (port step 8c), under `/portal/{clinic}`. Its own sign-in: a phone code gives a `pat_…` token that
//! opens only these routes; staff tokens never open them. Answers never say whether a number belongs to a patient.

use super::bookings::{company_any, shows_codes};
use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_notify::push;
use clinicflow_store::Db;
use clinicflow_store::repo::patient_messages as pm;
use clinicflow_store::repo::{feedback, patient_record, patients, pay_online, portal, prescription};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/portal/{slug}", get(info))
        .route("/portal/{slug}/code", post(code))
        .route("/portal/{slug}/sign-in", post(sign_in))
        .route("/portal/{slug}/sign-out", post(sign_out))
        .route("/portal/{slug}/me", get(me))
        .route("/portal/{slug}/people", post(add_person))
        .route("/portal/{slug}/people/{id}", get(overview))
        .route("/portal/{slug}/people/{id}/pay", post(pay))
        .route("/portal/{slug}/people/{id}/reports/{kind}/{report}", get(report))
        .route("/portal/{slug}/people/{id}/visits/{visit}/prescription", post(prescription_pdf))
        .route("/portal/{slug}/bookings/{id}/cancel", post(cancel))
        .route("/portal/{slug}/bookings/{id}/check-in", post(check_in))
        .route("/portal/{slug}/people/{id}/documents/{doc}", post(document))
        .route("/portal/{slug}/visits/{id}/feedback", post(rate))
        .route("/portal/{slug}/manifest", get(manifest))
        .route("/portal/{slug}/messages", get(choices).post(set_choices))
        .route("/portal/{slug}/push", get(push_key).post(push_on).delete(push_off))
}

const MODULE: &str = "patient_portal";

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn token(h: &HeaderMap) -> Option<&str> {
    h.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ").filter(|t| t.starts_with("pat_"))
}

/// The clinic's database and the signed-in phone.
async fn patient(s: &AppState, slug: &str, h: &HeaderMap) -> Result<(Db, String), ApiError> {
    let (_, db) = company_any(s, slug, MODULE).await?;
    let t = token(h).ok_or_else(ApiError::unauthorized)?;
    let phone = portal::phone_of(&db, t).await.map_err(|_| ApiError::unauthorized())?;
    Ok((db, phone))
}

async fn info(State(s): State<AppState>, Path(slug): Path<String>) -> ApiResult<Json<Value>> {
    let (t, _) = company_any(&s, &slug, MODULE).await?;
    ok(json!({"name": t.name, "booking": t.has_module("booking")}))
}

#[derive(Deserialize)]
struct Phone {
    phone: String,
}

async fn code(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap, Json(p): Json<Phone>) -> ApiResult<Json<Value>> {
    let (t, db) = company_any(&s, &slug, MODULE).await?;
    // The page shows the code only for the made-up demo clinic. Real records always need a code sent to the phone.
    let demo = shows_codes(&s, &t);
    if !demo && !s.whatsapp.can_send_codes(&db).await? {
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "code_unavailable", "Sign-in codes cannot be sent yet. Please call the clinic."));
    }
    super::account::may_ask_code(&h)?;
    let code = format!("{:06}", rand::random::<u32>() % 1_000_000);
    portal::code_send(&db, &p.phone, &code).await?;
    if demo {
        return ok(json!({"sent": true, "test_code": code}));
    }
    // Only registered numbers get a message, sent in the background so the answer looks the same either way.
    let phone = patients::normalize_phone(&p.phone);
    tokio::spawn(async move {
        match portal::people(&db, &phone).await {
            Ok(v) if !v.is_empty() => {
                if let Err(e) = s.whatsapp.send_code(&db, &phone, &code).await {
                    tracing::warn!("portal sign-in code not sent: {e}");
                }
            }
            _ => {}
        }
    });
    ok(json!({"sent": true}))
}

#[derive(Deserialize)]
struct SignIn {
    phone: String,
    code: String,
}

async fn sign_in(State(s): State<AppState>, Path(slug): Path<String>, Json(b): Json<SignIn>) -> ApiResult<Json<Value>> {
    let (_, db) = company_any(&s, &slug, MODULE).await?;
    let token = format!("pat_{}", hex::encode(rand::random::<[u8; 32]>()));
    let phone = portal::sign_in(&db, &b.phone, &b.code, &token).await?;
    ok(json!({"token": token, "people": portal::people(&db, &phone).await?}))
}

#[derive(Deserialize)]
struct SignOut {
    #[serde(default)]
    everywhere: bool,
}

async fn sign_out(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap, Json(b): Json<SignOut>) -> ApiResult<Json<Value>> {
    let (db, _) = patient(&s, &slug, &h).await?;
    portal::sign_out(&db, token(&h).unwrap_or_default(), b.everywhere).await?;
    ok(true)
}

/// Which messages this phone wants, and its quiet hours.
async fn choices(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    let (sms, email) = s.whatsapp.reach();
    let ways: Vec<Value> = pm::WAYS
        .iter()
        .filter(|w| match w.0 {
            "sms" => sms,
            "email" => email,
            _ => true,
        })
        .map(|w| json!({"key": w.0, "label": w.1}))
        .collect();
    let kinds: Vec<Value> = pm::KINDS.iter().map(|k| json!({"key": k.0, "label": k.1})).collect();
    ok(json!({"kinds": kinds, "ways": ways, "choices": pm::choices(&db, &phone).await?}))
}

async fn set_choices(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap, Json(c): Json<pm::Choices>) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    pm::set_choices(&db, &phone, &c).await?;
    ok(true)
}

async fn me(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    ok(json!({"people": portal::people(&db, &phone).await?}))
}

async fn add_person(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap, Json(n): Json<portal::NewPerson>) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    let id = portal::add_person(&db, &phone, &n).await?;
    ok(json!({"id": id, "people": portal::people(&db, &phone).await?}))
}

async fn overview(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    let t = s.tenants.by_slug(&slug).await?;
    let pay = s.payments.ready(&t, &db).await?;
    let mut o = portal::overview(&db, &phone, &id).await?;
    // Back from paying: hear from the gateway now rather than in a few minutes.
    if pay && o.due > 0 {
        let mut asked = false;
        for bill in pay_online::dues_of(&db, &id).await? {
            for r in pay_online::of_bill(&db, &bill).await?.iter().filter(|r| r.status == "created") {
                asked = true;
                if let Err(e) = s.payments.check(&db, r).await {
                    tracing::warn!("payment not checked: {e}");
                }
            }
        }
        if asked {
            o = portal::overview(&db, &phone, &id).await?;
        }
    }
    let payable = if pay { pay_online::due_of(&db, &id).await? } else { 0 };
    let mut v = json!(o);
    v["payable"] = json!(payable);
    // Checking in needs the queue.
    if !t.has_module("reception") {
        for b in v["upcoming"].as_array_mut().into_iter().flatten() {
            b["can_check_in"] = json!(false);
        }
    }
    v["pay_fee"] = json!(pay_online::patient_fee(&db, payable).await?);
    ok(v)
}

/// Pay everything this person owes, on the gateway's own page. In practice mode the bills are simply marked paid.
async fn pay(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    portal::allowed(&db, &phone, &id).await?;
    let t = s.tenants.by_slug(&slug).await?;
    if !s.payments.ready(&t, &db).await? {
        return Err(ApiError::invalid("Please pay at the clinic"));
    }
    let r = s.payments.request(&t, &db, &pay_online::dues_of(&db, &id).await?, "link", None).await?;
    if s.payments.practice() {
        s.payments.pretend(&db, &r).await?;
        return ok(json!({"practice": true}));
    }
    ok(json!({"url": r.url}))
}

async fn report(State(s): State<AppState>, Path((slug, id, kind, report)): Path<(String, String, String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    ok(portal::report(&db, &phone, &id, &kind, &report).await?)
}

/// A link to a visit's prescription as a PDF, good for five minutes.
async fn prescription_pdf(State(s): State<AppState>, Path((slug, id, visit)): Path<(String, String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    let p = prescription::for_patient(&db, &phone, &id, &visit).await?;
    super::patients::paper_link(&s, &slug, p.name, p.bytes)
}

async fn cancel(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    portal::cancel(&db, &phone, &id).await?;
    ok(true)
}

async fn check_in(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    if !s.tenants.by_slug(&slug).await?.has_module("reception") {
        return Err(ApiError::invalid("Please check in at the front desk"));
    }
    let place = portal::check_in(&db, &phone, &id).await?;
    ok(json!({"pay_first": place.is_none(), "place": place}))
}

/// A link to a paper the clinic shared, good for five minutes.
async fn document(State(s): State<AppState>, Path((slug, id, doc)): Path<(String, String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    portal::allowed(&db, &phone, &id).await?;
    let (d, path) = patient_record::open_portal_document(&db, &id, &doc).await?;
    let t = s.tenants.by_slug(&slug).await?;
    super::patients::file_link(&s, &t.slug, db.device_id(), d, path, "The clinic has not put this file online yet. Please ask them for it.").await
}

#[derive(Deserialize)]
struct Rating {
    rating: i64,
    #[serde(default)]
    comment: Option<String>,
}

async fn rate(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap, Json(b): Json<Rating>) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    feedback::rate(&db, &phone, &id, b.rating, b.comment.as_deref(), "portal").await?;
    ok(json!({"review_url": feedback::review_url(&db).await?}))
}

/// So the portal can be put on the phone's home screen, under the clinic's name.
async fn manifest(State(s): State<AppState>, Path(slug): Path<String>) -> ApiResult<impl axum::response::IntoResponse> {
    let (t, _) = company_any(&s, &slug, MODULE).await?;
    let page = format!("/p/{}", t.slug);
    let m = json!({
        "id": page, "start_url": page, "scope": page, "name": t.name, "short_name": t.name, "display": "standalone",
        "background_color": "#F4F6F5", "theme_color": "#134F80",
        "icons": [
            {"src": "/clinicflow-mark.svg", "sizes": "any", "type": "image/svg+xml"},
            {"src": "/apple-touch-icon.png", "sizes": "180x180", "type": "image/png"},
        ],
    });
    Ok(([(header::CONTENT_TYPE, "application/manifest+json")], m.to_string()))
}

async fn push_key(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap) -> ApiResult<Json<Value>> {
    patient(&s, &slug, &h).await?;
    ok(json!({"key": s.whatsapp.push_key().await?}))
}

#[derive(Deserialize)]
struct PushOn {
    #[serde(flatten)]
    phone: portal::Phone,
    /// Turned on just now: send a first notification.
    #[serde(default)]
    hello: bool,
}

async fn push_on(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap, Json(b): Json<PushOn>) -> ApiResult<Json<Value>> {
    let (t, _) = company_any(&s, &slug, MODULE).await?;
    let (db, _) = patient(&s, &slug, &h).await?;
    push::check(&b.phone)?;
    let phone = portal::Phone { link: format!("/p/{}", t.slug), ..b.phone };
    if b.hello {
        s.whatsapp.push_hello(&phone, &format!("Your token, bookings and reports from {}.", t.name)).await?;
    }
    portal::push_on(&db, token(&h).unwrap_or_default(), &phone, &phone.link).await?;
    ok(true)
}

async fn push_off(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, _) = patient(&s, &slug, &h).await?;
    portal::push_off(&db, token(&h).unwrap_or_default()).await?;
    ok(true)
}
