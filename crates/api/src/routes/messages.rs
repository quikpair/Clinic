//! Messages to patients: which events are sent and what was sent (Settings › Patient messages, port step 8a).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{feedback, patient_messages as pm};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/patient-messages", get(log))
        .route("/patient-messages/switches", get(switches).post(set_switch))
        .route("/patient-messages/ways", post(set_way))
        .route("/patient-messages/review-link", post(set_review_link))
        .route("/patients/{id}/messages", get(of_patient))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn admin(a: &Auth) -> Result<(), ApiError> {
    if a.user.is_admin() { Ok(()) } else { Err(ApiError::forbidden("Only an administrator can see this")) }
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    limit: Option<i64>,
}

async fn log(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    ok(pm::log(&a.db, None, q.limit.unwrap_or(100).clamp(1, 500)).await?)
}

async fn of_patient(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    ok(pm::log(&a.db, Some(&id), 50).await?)
}

async fn switches(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    admin(&a)?;
    ok(json!({
        "switches": pm::switches(&a.db).await?,
        "whatsapp_connected": clinicflow_store::repo::whatsapp::active_number_count(&a.db).await? > 0,
        "ways": [
            {"way": "sms", "label": "SMS", "ready": s.whatsapp.reach().0, "on": pm::way_on(&a.db, "sms").await?},
            {"way": "email", "label": "Email", "ready": s.whatsapp.reach().1, "on": pm::way_on(&a.db, "email").await?},
        ],
        "review_url": feedback::review_url(&a.db).await?,
    }))
}

#[derive(Deserialize)]
struct Switch {
    event: String,
    on: bool,
}

async fn set_switch(a: Auth, Json(b): Json<Switch>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    let mut tx = a.db.begin().await?;
    pm::set_switch(&mut tx, &b.event, b.on).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Way {
    way: String,
    on: bool,
}

async fn set_way(a: Auth, Json(b): Json<Way>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    let mut tx = a.db.begin().await?;
    pm::set_way(&mut tx, &b.way, b.on).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct ReviewLink {
    url: String,
}

async fn set_review_link(a: Auth, Json(b): Json<ReviewLink>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    let mut tx = a.db.begin().await?;
    feedback::set_review_url(&mut tx, &b.url).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}
