//! Patients, check-in, today's list, the doctor's Finish, notifications.

use crate::error::ApiResult;
use crate::{AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{billing, notifications, patients, visits};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/doctors", get(doctors))
        .route("/patients", get(search).post(create))
        .route("/patients/{id}", get(patient))
        .route("/visits", post(check_in))
        .route("/visits/today", get(today))
        .route("/visits/{id}/finish", post(finish))
        .route("/notifications", get(my_notifications))
        .route("/notifications/{id}/read", post(read))
}

async fn doctors(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": visits::doctors(&a.db).await?})))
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
    let p = patients::create(&mut tx, &p).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": p})))
}

async fn patient(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let p = patients::get(&a.db, &id).await?;
    let due = billing::patient_due(&a.db, &id).await?;
    Ok(Json(json!({"data": p, "due": due})))
}

async fn check_in(a: Auth, Json(c): Json<visits::CheckIn>) -> ApiResult<Json<Value>> {
    a.require(Permission::VisitsCheckIn)?;
    let mut tx = a.db.begin().await?;
    let v = visits::check_in(&mut tx, &c).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": v})))
}

#[derive(Deserialize)]
struct Today {
    doctor_id: Option<String>,
}

async fn today(a: Auth, Query(t): Query<Today>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    Ok(Json(json!({"data": visits::today_list(&a.db, t.doctor_id.as_deref().filter(|d| !d.is_empty())).await?})))
}

async fn finish(a: Auth, Path(id): Path<String>, Json(f): Json<visits::Finish>) -> ApiResult<Json<Value>> {
    a.require(Permission::VisitsFinish)?;
    let mut tx = a.db.begin().await?;
    visits::finish(&mut tx, &id, &f).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

async fn my_notifications(a: Auth) -> ApiResult<Json<Value>> {
    let list = notifications::for_user(&a.db, &a.user.id, &a.user.role, 50).await?;
    let unread = list.iter().filter(|n| n.read_at.is_none()).count();
    Ok(Json(json!({"data": list, "unread": unread})))
}

async fn read(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    notifications::mark_read(&a.db, &id).await?;
    Ok(Json(json!({"ok": true})))
}
