//! Patient portal API (port step 8c), under `/portal/{clinic}`. Its own sign-in: a phone code gives a `pat_…` token that
//! opens only these routes; staff tokens never open them. Answers never say whether a number belongs to a patient.

use super::bookings::company_any;
use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_notify::config::Driver;
use clinicflow_store::Db;
use clinicflow_store::repo::{patients, portal};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/portal/{slug}", get(info))
        .route("/portal/{slug}/code", post(code))
        .route("/portal/{slug}/sign-in", post(sign_in))
        .route("/portal/{slug}/sign-out", post(sign_out))
        .route("/portal/{slug}/me", get(me))
        .route("/portal/{slug}/people/{id}", get(overview))
        .route("/portal/{slug}/people/{id}/reports/{kind}/{report}", get(report))
        .route("/portal/{slug}/bookings/{id}/cancel", post(cancel))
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

async fn code(State(s): State<AppState>, Path(slug): Path<String>, Json(p): Json<Phone>) -> ApiResult<Json<Value>> {
    let (t, db) = company_any(&s, &slug, MODULE).await?;
    // The page shows the code only for the made-up demo clinic. Real records always need a code sent to the phone.
    let demo = t.slug == "demo" && s.whatsapp.cfg.driver == Driver::Fake;
    if !demo && !s.whatsapp.can_send_codes(&db).await? {
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "code_unavailable", "Sign-in codes cannot be sent yet. Please call the clinic."));
    }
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

async fn me(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    ok(json!({"people": portal::people(&db, &phone).await?}))
}

async fn overview(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    ok(portal::overview(&db, &phone, &id).await?)
}

async fn report(State(s): State<AppState>, Path((slug, id, kind, report)): Path<(String, String, String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    ok(portal::report(&db, &phone, &id, &kind, &report).await?)
}

async fn cancel(State(s): State<AppState>, Path((slug, id)): Path<(String, String)>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (db, phone) = patient(&s, &slug, &h).await?;
    portal::cancel(&db, &phone, &id).await?;
    ok(true)
}
