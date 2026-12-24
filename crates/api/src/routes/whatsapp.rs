//! WhatsApp: settings (Embedded Signup with coexistence), numbers, inbox, and Meta's webhook.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_notify::whatsapp::{Complete, Typed, WaError};
use clinicflow_store::repo::whatsapp as wa;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/whatsapp/session", get(session))
        .route("/whatsapp/onboarding/complete", post(complete))
        .route("/whatsapp/quikpair", post(quikpair))
        .route("/whatsapp/simulator", post(simulate))
        .route("/whatsapp/numbers", get(numbers))
        .route("/whatsapp/numbers/{id}", delete(disconnect))
        .route("/whatsapp/templates", get(templates).post(submit_templates))
        .route("/whatsapp/templates/check", post(check_templates))
        .route("/whatsapp/conversations", get(conversations))
        .route("/whatsapp/conversations/{id}/messages", get(messages))
        .route("/whatsapp/conversations/{id}/reply", post(reply))
        .route("/whatsapp/conversations/{id}/state", post(set_state))
}

pub fn webhook_routes() -> Router<AppState> {
    Router::new()
        .route("/webhooks/whatsapp", get(verify).post(receive))
        .route("/webhooks/whatsapp/flows", post(flow))
        .route("/webhooks/quikpair/{number}", post(quikpair_news))
        .route("/webhooks/quikpair/{number}/flows", post(quikpair_form))
}

async fn session(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppManage)?;
    Ok(Json(json!({"data": s.whatsapp.session()})))
}

async fn complete(State(s): State<AppState>, a: Auth, Json(c): Json<Complete>) -> ApiResult<Json<Value>> {
    a.require(Permission::WhatsAppManage)?;
    let n = s.whatsapp.complete(&a.tenant, &c).await?;
    Ok(Json(json!({"data": n})))
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

/// Connect the number behind a Quikpair API key.
async fn quikpair(State(s): State<AppState>, a: Auth, Json(k): Json<Key>) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppManage)?;
    Ok(Json(json!({"data": s.whatsapp.connect_quikpair(&a.tenant, &k.key).await?})))
}

/// The test chat: a message as if a patient sent it, answered at once. Only where nothing reaches Meta.
async fn simulate(State(s): State<AppState>, a: Auth, Json(t): Json<Typed>) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppManage)?;
    let conv = s.whatsapp.simulate(&a.db, &t).await?;
    Ok(Json(json!({"data": {"messages": wa::messages(&a.db, &conv, 60).await?, "choices": s.whatsapp.choices(&a.db, &conv).await?}})))
}

async fn numbers(a: Auth) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    Ok(Json(json!({"data": wa::numbers(&a.db).await?})))
}

async fn disconnect(State(s): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::WhatsAppManage)?;
    s.whatsapp.disconnect(&a.tenant, &id).await?;
    Ok(Json(json!({"ok": true})))
}

async fn templates(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppManage)?;
    Ok(Json(json!({"data": s.whatsapp.templates(&a.tenant).await?})))
}

/// Ask Meta how the templates stand now.
async fn check_templates(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppManage)?;
    Ok(Json(json!({"data": s.whatsapp.check_templates(&a.tenant).await?})))
}

#[derive(Deserialize)]
struct Submit {
    /// The address of the clinic's patient portal, as the browser knows it.
    #[serde(default)]
    portal: Option<String>,
}

async fn submit_templates(State(s): State<AppState>, a: Auth, Json(b): Json<Submit>) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppManage)?;
    // A button to the portal only when there is one that opens from the patient's phone.
    let own = format!("/p/{}", a.tenant.slug);
    let portal = b.portal.filter(|p| a.tenant.has_module("patient_portal") && p.starts_with("https://") && p.ends_with(&own));
    Ok(Json(json!({"data": s.whatsapp.submit_templates(&a.tenant, portal.as_deref()).await?})))
}

#[derive(Deserialize)]
struct StateQ {
    state: Option<String>,
}

async fn conversations(a: Auth, Query(q): Query<StateQ>) -> ApiResult<Json<Value>> {
    a.module("whatsapp")?;
    a.require(Permission::WhatsAppReply)?;
    Ok(Json(json!({"data": wa::conversations(&a.db, q.state.as_deref().filter(|s| !s.is_empty()), 100).await?})))
}

async fn messages(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::WhatsAppReply)?;
    let conv = wa::conversation_by_id(&a.db, &id).await?;
    Ok(Json(json!({"conversation": conv, "data": wa::messages(&a.db, &id, 200).await?})))
}

#[derive(Deserialize)]
struct Reply {
    text: String,
}

async fn reply(State(s): State<AppState>, a: Auth, Path(id): Path<String>, Json(r): Json<Reply>) -> ApiResult<Json<Value>> {
    a.require(Permission::WhatsAppReply)?;
    s.whatsapp.reply(&a.db, &id, &r.text, &a.user.id).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct SetState {
    state: String,
}

async fn set_state(State(s): State<AppState>, a: Auth, Path(id): Path<String>, Json(b): Json<SetState>) -> ApiResult<Json<Value>> {
    a.require(Permission::WhatsAppReply)?;
    s.whatsapp.set_state(&a.db, &id, &b.state).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Hub {
    #[serde(rename = "hub.mode")]
    mode: Option<String>,
    #[serde(rename = "hub.verify_token")]
    token: Option<String>,
    #[serde(rename = "hub.challenge")]
    challenge: Option<String>,
}

/// Meta's subscription check.
async fn verify(State(s): State<AppState>, Query(h): Query<Hub>) -> impl IntoResponse {
    match s.whatsapp.verify_subscription(h.mode.as_deref(), h.token.as_deref(), h.challenge.as_deref()) {
        Some(c) => (StatusCode::OK, c).into_response(),
        None => StatusCode::FORBIDDEN.into_response(),
    }
}

/// The booking form inside WhatsApp asks for its next screen (sealed; the status codes are Meta's).
async fn flow(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> Result<impl IntoResponse, ApiError> {
    let sig = headers.get("x-hub-signature-256").and_then(|v| v.to_str().ok());
    let (code, text) = s.whatsapp.flow_request(&body, sig).await?;
    Ok((StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), [("content-type", "text/plain")], text))
}

/// Meta's webhook: signature first, then store and answer 200 at once; the worker does the rest.
async fn receive(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    let sig = headers.get("x-hub-signature-256").and_then(|v| v.to_str().ok());
    let stored = s.whatsapp.receive(&body, sig).await?;
    Ok(Json(json!({"stored": stored})))
}

fn quikpair_sign(headers: &HeaderMap) -> &str {
    headers.get("x-quikpair-signature").and_then(|v| v.to_str().ok()).unwrap_or_default()
}

/// News from Quikpair about one number: the same as Meta's webhook, with its own signature.
async fn quikpair_news(State(s): State<AppState>, Path(number): Path<String>, headers: HeaderMap, body: Bytes) -> Result<axum::response::Response, ApiError> {
    match s.whatsapp.receive_quikpair(&number, &body, quikpair_sign(&headers)).await {
        Ok(stored) => Ok(Json(json!({"stored": stored})).into_response()),
        Err(WaError::BadSignature) => Ok((StatusCode::UNAUTHORIZED, Json(json!({"ok": false}))).into_response()),
        Err(e) => Err(e.into()),
    }
}

/// The booking form of a number in Quikpair asks for its next screen.
async fn quikpair_form(State(s): State<AppState>, Path(number): Path<String>, headers: HeaderMap, body: Bytes) -> Result<impl IntoResponse, ApiError> {
    Ok(match s.whatsapp.quikpair_form(&number, &body, quikpair_sign(&headers)).await? {
        None => (StatusCode::UNAUTHORIZED, Json(json!({"ok": false}))),
        Some(Value::Null) => (StatusCode::GONE, Json(json!({"ok": false, "error": "form_closed"}))),
        Some(v) => (StatusCode::OK, Json(v)),
    })
}
