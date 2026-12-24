//! Paying online (port step 9h): Settings › Online payment, links and QR codes for a bill, and Razorpay's webhook.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::{Permission, Role};
use clinicflow_store::repo::{billing, pay_online as po};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/online-payment", get(settings).post(connect))
        .route("/online-payment/disconnect", post(disconnect))
        .route("/online-payment/webhook-secret", post(webhook_secret))
        .route("/online-payment/fees", get(fees).post(save_fees))
        .route("/billing/bills/{id}/online", get(of_bill).post(ask))
        .route("/online-payment/requests/{id}/{what}", post(act))
}

pub fn webhook_routes() -> Router<AppState> {
    Router::new().route("/webhooks/payments/razorpay/{slug}", post(webhook))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// Where the company's money goes is for its owner only.
fn owner(a: &Auth) -> Result<(), ApiError> {
    a.module("billing")?;
    if a.user.role_list().contains(&Role::CompanyAdmin) { Ok(()) } else { Err(ApiError::forbidden("Only a company administrator can do this")) }
}

fn collect(a: &Auth) -> Result<(), ApiError> {
    a.module("billing")?;
    a.require(Permission::PaymentsCollect)
}

async fn settings(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    owner(&a)?;
    let acc = po::account(&a.db).await?;
    ok(json!({
        "practice": s.payments.practice(),
        "key_id": acc.as_ref().map(|x| x.key_id.clone()),
        "webhook": acc.is_some_and(|x| x.webhook_sealed.is_some()),
        "webhook_url": s.payments.webhook_url(&a.tenant),
    }))
}

#[derive(Deserialize)]
struct Connect {
    key_id: String,
    #[serde(default)]
    key_secret: String,
}

async fn connect(State(s): State<AppState>, a: Auth, Json(b): Json<Connect>) -> ApiResult<Json<Value>> {
    owner(&a)?;
    s.payments.connect(&a.db, &b.key_id, &b.key_secret).await?;
    ok(true)
}

async fn disconnect(a: Auth) -> ApiResult<Json<Value>> {
    owner(&a)?;
    po::forget_account(&a.db).await?;
    ok(true)
}

async fn fees(a: Auth) -> ApiResult<Json<Value>> {
    owner(&a)?;
    ok(billing::fees(&a.db).await?)
}

async fn save_fees(a: Auth, Json(b): Json<billing::Fees>) -> ApiResult<Json<Value>> {
    owner(&a)?;
    let mut tx = a.db.begin().await?;
    billing::save_fees(&mut tx, &b).await?;
    tx.commit().await?;
    ok(true)
}

async fn webhook_secret(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    owner(&a)?;
    ok(json!({"secret": s.payments.webhook_secret(&a.db).await?}))
}

async fn of_bill(State(s): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    collect(&a)?;
    let due = po::bill_due(&a.db, &id).await?;
    ok(
        json!({"fee": po::patient_fee(&a.db, due).await?, "ready": s.payments.ready(&a.tenant, &a.db).await?, "practice": s.payments.practice(), "requests": po::of_bill(&a.db, &id).await?}),
    )
}

#[derive(Deserialize)]
struct Ask {
    kind: String,
    /// Send the link to the patient.
    #[serde(default)]
    send: bool,
}

async fn ask(State(s): State<AppState>, a: Auth, Path(id): Path<String>, Json(b): Json<Ask>) -> ApiResult<Json<Value>> {
    collect(&a)?;
    let r = s.payments.request(&a.tenant, &a.db, &[id], &b.kind, Some(&a.user.id)).await?;
    if b.send {
        po::send(&a.db, &r).await?;
    }
    ok(r)
}

async fn act(State(s): State<AppState>, a: Auth, Path((id, what)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    collect(&a)?;
    let r = po::get(&a.db, &id).await?;
    match what.as_str() {
        "check" => s.payments.check(&a.db, &r).await?,
        "cancel" => s.payments.cancel(&a.db, &r).await?,
        "practice" => s.payments.pretend(&a.db, &r).await?,
        _ => return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "Not found")),
    }
    ok(po::get(&a.db, &id).await?)
}

/// Signature first. Anything but 200 makes Razorpay send it again later; the same event twice changes nothing.
async fn webhook(State(s): State<AppState>, Path(slug): Path<String>, h: HeaderMap, body: Bytes) -> Result<StatusCode, ApiError> {
    let Ok(t) = s.tenants.by_slug(&slug).await else { return Ok(StatusCode::UNAUTHORIZED) };
    let sig = h.get("x-razorpay-signature").and_then(|v| v.to_str().ok()).unwrap_or_default();
    Ok(if s.payments.webhook(&t, &body, sig).await?.is_some() { StatusCode::OK } else { StatusCode::UNAUTHORIZED })
}
