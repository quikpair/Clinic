//! Attendance (doc 13): one's own under `/attendance`, everyone's under `/staff-attendance` (permission
//! `hrm.attendance`), and the clinic's place and the company's rules under `/admin`. Every route needs the module `hrm`.

use super::admin::Admin;
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{FromRequestParts, Path, Query};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::attendance::Rules;
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::admin::Scope;
use clinicflow_store::repo::attendance::{self as att, AddTime, ClinicPlace, Decision, Fix, Press, ShiftInput, StaffShiftInput};
use clinicflow_store::{now_ms, today};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/attendance", get(mine))
        .route("/attendance/press", post(press))
        .route("/attendance/correction", post(correction))
        .route("/attendance/days/{day}", get(my_day))
        .route("/staff-attendance/today", get(board))
        .route("/staff-attendance/waiting", get(waiting))
        .route("/staff-attendance/month", get(month))
        .route("/staff-attendance/people/{id}/days/{day}", get(day))
        .route("/staff-attendance/sessions/{id}/decide", post(decide))
        .route("/staff-attendance/sessions/{id}/check-out", post(check_out))
        .route("/staff-attendance/add", post(add))
        .route("/staff-attendance/shifts", get(shifts).post(save_shift))
        .route("/staff-attendance/shifts/{id}/remove", post(remove_shift))
        .route("/staff-attendance/people/{id}/shift", post(set_shift))
        .route("/staff-attendance/people/{id}/pin", post(new_pin).delete(no_pin))
        .route("/admin/attendance-rules", get(rules).post(save_rules))
        .route("/admin/clinics/{id}/attendance-place", get(place).post(save_place))
}

const MODULE: &str = "hrm";

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// Anyone signed in, for their own record.
struct Me(Auth);

impl FromRequestParts<AppState> for Me {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let a = Auth::from_request_parts(parts, state).await?;
        a.module(MODULE)?;
        Ok(Me(a))
    }
}

/// Someone who looks after attendance, and the clinics they do it for.
struct Manager {
    a: Auth,
    scope: Scope,
}

impl FromRequestParts<AppState> for Manager {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let a = Auth::from_request_parts(parts, state).await?;
        a.module(MODULE)?;
        a.require(Permission::HrmAttendance)?;
        let scope = att::scope(&a.db, &a.user.id).await?;
        Ok(Manager { a, scope })
    }
}

#[derive(Deserialize)]
struct Month {
    #[serde(default)]
    month: String,
}

impl Month {
    fn get(self) -> String {
        if self.month.is_empty() { today().chars().take(7).collect() } else { self.month }
    }
}

async fn mine(Me(a): Me, Query(m): Query<Month>) -> ApiResult<Json<Value>> {
    ok(att::mine(&a.db, &a.user.id, &m.get(), now_ms()).await?)
}

/// The ClinicFlow team helping as someone never writes that person's attendance.
fn themself(a: &Auth) -> Result<(), ApiError> {
    if a.user.helper.is_some() { Err(ApiError::forbidden("Only the person can check in or out")) } else { Ok(()) }
}

#[derive(Deserialize)]
struct PressBody {
    what: Press,
    #[serde(flatten)]
    fix: Fix,
}

async fn press(Me(a): Me, Json(b): Json<PressBody>) -> ApiResult<Json<Value>> {
    themself(&a)?;
    ok(att::press(&a.db, &a.user.id, b.what, &b.fix, now_ms()).await?)
}

#[derive(Deserialize)]
struct Correction {
    session: String,
    left_at: String,
    reason: String,
}

async fn correction(Me(a): Me, Json(b): Json<Correction>) -> ApiResult<Json<Value>> {
    themself(&a)?;
    att::ask_correction(&a.db, &a.user.id, &b.session, &b.left_at, &b.reason, now_ms()).await?;
    ok(true)
}

async fn my_day(Me(a): Me, Path(day): Path<String>) -> ApiResult<Json<Value>> {
    ok(att::day_page(&a.db, None, &a.user.id, &day, now_ms()).await?)
}

async fn board(m: Manager) -> ApiResult<Json<Value>> {
    ok(att::today(&m.a.db, &m.scope, now_ms()).await?)
}

async fn waiting(m: Manager) -> ApiResult<Json<Value>> {
    ok(att::review_count(&m.a.db, &m.scope, now_ms()).await?)
}

async fn month(m: Manager, Query(q): Query<Month>) -> ApiResult<Json<Value>> {
    ok(att::month(&m.a.db, &m.scope, &q.get(), now_ms()).await?)
}

async fn day(m: Manager, Path((id, day)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ok(att::day_page(&m.a.db, Some(&m.scope), &id, &day, now_ms()).await?)
}

async fn decide(m: Manager, Path(id): Path<String>, Json(d): Json<Decision>) -> ApiResult<Json<Value>> {
    att::decide(&m.a.db, &m.scope, &m.a.user.id, &id, &d, now_ms()).await?;
    ok(true)
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn check_out(m: Manager, Path(id): Path<String>, Json(b): Json<Reason>) -> ApiResult<Json<Value>> {
    att::check_out_now(&m.a.db, &m.scope, &m.a.user.id, &id, &b.reason, now_ms()).await?;
    ok(true)
}

async fn add(m: Manager, Json(t): Json<AddTime>) -> ApiResult<Json<Value>> {
    att::add_time(&m.a.db, &m.scope, &m.a.user.id, &t, now_ms()).await?;
    ok(true)
}

async fn shifts(m: Manager) -> ApiResult<Json<Value>> {
    ok(att::shift_board(&m.a.db, &m.scope, now_ms()).await?)
}

async fn save_shift(m: Manager, Json(s): Json<ShiftInput>) -> ApiResult<Json<Value>> {
    att::check_whole_company(&m.a.db, &m.scope).await?;
    ok(json!({"id": att::save_shift(&m.a.db, &s).await?}))
}

async fn remove_shift(m: Manager, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    att::check_whole_company(&m.a.db, &m.scope).await?;
    att::remove_shift(&m.a.db, &id, now_ms()).await?;
    ok(true)
}

async fn set_shift(m: Manager, Path(id): Path<String>, Json(s): Json<StaffShiftInput>) -> ApiResult<Json<Value>> {
    att::set_staff_shift(&m.a.db, &m.scope, &id, &s, now_ms()).await?;
    ok(true)
}

async fn new_pin(m: Manager, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    ok(json!({"pin": att::set_pin(&m.a.db, &m.scope, &id, true).await?}))
}

async fn no_pin(m: Manager, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    att::set_pin(&m.a.db, &m.scope, &id, false).await?;
    ok(true)
}

async fn rules(ad: Admin) -> ApiResult<Json<Value>> {
    ad.a.module(MODULE)?;
    ok(att::rules(&ad.a.db).await?)
}

async fn save_rules(ad: Admin, Json(r): Json<Rules>) -> ApiResult<Json<Value>> {
    ad.a.module(MODULE)?;
    ad.a.require(Permission::HrmAttendance)?;
    att::check_whole_company(&ad.a.db, &ad.scope).await?;
    att::save_rules(&ad.a.db, &r).await?;
    ok(r)
}

async fn place(ad: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    ad.a.module(MODULE)?;
    if !ad.scope.clinic(&id) {
        return Err(clinicflow_store::StoreError::NotFound.into());
    }
    ok(att::place(&ad.a.db, &id).await?)
}

async fn save_place(ad: Admin, Path(id): Path<String>, Json(p): Json<ClinicPlace>) -> ApiResult<Json<Value>> {
    ad.a.module(MODULE)?;
    ad.a.require(Permission::HrmAttendance)?;
    ok(att::save_place(&ad.a.db, &ad.scope, &id, &p, now_ms()).await?)
}
