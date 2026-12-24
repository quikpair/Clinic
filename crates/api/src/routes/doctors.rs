//! Settings › Doctors (admins) and My time off (doctors). Mock-up docs/mockups/patients-doctors.html.

use crate::error::ApiResult;
use crate::routes::admin::Admin;
use crate::{AppState, Auth};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput, Session, TimeOffInput};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/doctors", get(list).post(create))
        .route("/admin/doctors/requests", get(pending))
        .route("/admin/doctors/requests/{rid}/decide", post(decide))
        .route("/admin/doctors/{id}", get(one).post(save))
        .route("/admin/doctors/{id}/clinics", post(save_clinic))
        .route("/admin/doctors/{id}/clinics/{cid}/remove", post(remove_clinic))
        .route("/admin/doctors/{id}/hours/{cid}", get(hours).post(save_hours))
        .route("/admin/doctors/{id}/time-off", post(add_time_off))
        .route("/admin/doctors/{id}/time-off/{eid}/remove", post(remove_time_off))
        .route("/my/time-off", get(mine).post(ask))
        .route("/my/time-off/{rid}/withdraw", post(withdraw))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

async fn list(ad: Admin) -> ApiResult<Json<Value>> {
    ok(doctors::doctors(&ad.a.db, &ad.scope).await?)
}

async fn create(State(s): State<AppState>, ad: Admin, Json(d): Json<DoctorInput>) -> ApiResult<Json<Value>> {
    super::admin::room(&s, &ad, "doctors").await?;
    ok(doctors::save_doctor(&ad.a.db, &ad.scope, None, &d).await?)
}

/// A doctor with everything on their page: clinics and fees, upcoming time off, requests.
async fn one(ad: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let db = &ad.a.db;
    ok(json!({
        "doctor": doctors::doctor(db, &ad.scope, &id).await?,
        "time_off": doctors::time_off(db, &id).await?,
        "requests": doctors::requests_of(db, &id).await?,
    }))
}

async fn save(ad: Admin, Path(id): Path<String>, Json(d): Json<DoctorInput>) -> ApiResult<Json<Value>> {
    ok(doctors::save_doctor(&ad.a.db, &ad.scope, Some(&id), &d).await?)
}

async fn save_clinic(ad: Admin, Path(id): Path<String>, Json(f): Json<ClinicFee>) -> ApiResult<Json<Value>> {
    ok(doctors::save_clinic_fee(&ad.a.db, &ad.scope, &id, &f).await?)
}

async fn remove_clinic(ad: Admin, Path((id, cid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ok(doctors::remove_clinic(&ad.a.db, &ad.scope, &id, &cid).await?)
}

async fn hours(ad: Admin, Path((id, cid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    doctors::doctor(&ad.a.db, &ad.scope, &id).await?;
    ok(doctors::hours(&ad.a.db, &id, &cid).await?)
}

#[derive(Deserialize)]
struct Week {
    sessions: Vec<Session>,
}

async fn save_hours(ad: Admin, Path((id, cid)): Path<(String, String)>, Json(w): Json<Week>) -> ApiResult<Json<Value>> {
    ok(doctors::save_hours(&ad.a.db, &ad.scope, &id, &cid, &w.sessions).await?)
}

async fn add_time_off(ad: Admin, Path(id): Path<String>, Json(t): Json<TimeOffInput>) -> ApiResult<Json<Value>> {
    ok(doctors::add_time_off(&ad.a.db, &ad.scope, &id, &t, Some(&ad.a.user.id)).await?)
}

async fn remove_time_off(ad: Admin, Path((id, eid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ok(doctors::remove_time_off(&ad.a.db, &ad.scope, &id, &eid).await?)
}

async fn pending(ad: Admin) -> ApiResult<Json<Value>> {
    ok(doctors::pending(&ad.a.db, &ad.scope).await?)
}

#[derive(Deserialize)]
struct Decision {
    approve: bool,
    #[serde(default)]
    note: Option<String>,
}

/// Approve or decline. Bookings in the period are listed by Bookings once that is built (port step 3); none yet.
async fn decide(ad: Admin, Path(rid): Path<String>, Json(d): Json<Decision>) -> ApiResult<Json<Value>> {
    ok(doctors::decide(&ad.a.db, &ad.scope, &rid, d.approve, d.note.as_deref(), &ad.a.user.id).await?)
}

/// The signed-in doctor's requests (empty and `doctor: null` when the login is not linked to a doctor).
async fn mine(a: Auth) -> ApiResult<Json<Value>> {
    match doctors::doctor_of_user(&a.db, &a.user.id).await? {
        Some(d) => ok(json!({"doctor": {"id": d.id, "name": d.name, "clinics": d.clinics}, "requests": doctors::requests_of(&a.db, &d.id).await?})),
        None => ok(json!({"doctor": null, "requests": []})),
    }
}

async fn ask(a: Auth, Json(t): Json<TimeOffInput>) -> ApiResult<Json<Value>> {
    ok(doctors::ask(&a.db, &a.user.id, &t).await?)
}

async fn withdraw(a: Auth, Path(rid): Path<String>) -> ApiResult<Json<Value>> {
    ok(doctors::withdraw(&a.db, &a.user.id, &rid).await?)
}
