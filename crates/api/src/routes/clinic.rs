//! Practitioners, patients, check-in (encounters), today's list, the doctor's Finish, notifications.

use crate::error::ApiResult;
use crate::{AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{billing, encounters, notifications, patients};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/practitioners", get(practitioners))
        .route("/patients", get(search).post(create))
        .route("/patients/{id}", get(patient))
        .route("/encounters", post(check_in))
        .route("/encounters/today", get(today))
        .route("/encounters/{id}", get(encounter))
        .route("/encounters/{id}/finish", post(finish))
        .route("/notifications", get(my_notifications))
        .route("/notifications/{id}/read", post(read))
}

async fn practitioners(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": encounters::practitioners(&a.db, a.user.clinic_id.as_deref()).await?})))
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    q: String,
}

async fn search(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    Ok(Json(json!({"data": patients::search(&a.db, &q.q, 30).await?})))
}

async fn create(a: Auth, Json(p): Json<patients::NewPatient>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    let mut tx = a.db.begin().await?;
    let p = patients::create(&mut tx, &p, a.user.clinic_id.as_deref(), Some(&a.user.id)).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": p})))
}

async fn patient(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let p = patients::get(&a.db, &id).await?;
    let due = billing::patient_due(&a.db, &id).await?;
    Ok(Json(json!({"data": p, "due": due})))
}

async fn check_in(a: Auth, Json(c): Json<encounters::CheckIn>) -> ApiResult<Json<Value>> {
    a.require(Permission::EncountersCheckIn)?;
    let mut tx = a.db.begin().await?;
    let v = encounters::check_in(&mut tx, &c, Some(&a.user.id)).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": v})))
}

#[derive(Deserialize)]
struct Today {
    #[serde(alias = "doctor_id")]
    practitioner_id: Option<String>,
}

async fn today(a: Auth, Query(t): Query<Today>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    Ok(Json(json!({"data": encounters::today_list(&a.db, t.practitioner_id.as_deref().filter(|d| !d.is_empty())).await?})))
}

async fn encounter(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    Ok(Json(json!({"data": encounters::get(&a.db, &id).await?})))
}

async fn finish(a: Auth, Path(id): Path<String>, Json(f): Json<encounters::Finish>) -> ApiResult<Json<Value>> {
    a.require(Permission::EncountersFinish)?;
    let mut tx = a.db.begin().await?;
    encounters::finish(&mut tx, &id, &f, Some(&a.user.id)).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

async fn my_notifications(a: Auth) -> ApiResult<Json<Value>> {
    let list = notifications::for_user(&a.db, &a.user.id, 50).await?;
    let unread = list.iter().filter(|n| n.read_at.is_none()).count();
    Ok(Json(json!({"data": list, "unread": unread})))
}

async fn read(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    notifications::mark_read(&a.db, &a.user.id, &id).await?;
    Ok(Json(json!({"ok": true})))
}
