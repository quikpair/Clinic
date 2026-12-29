//! Leave, holidays, the roster, the staff record and salary (doc 13). One's own under `/my`; a manager's under
//! `/staff-…`. Salary and the record are kept on the server only, so a clinic PC says where to find them.

use super::patients::paper_link;
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::payroll::Pay;
use clinicflow_domain::roles::{Permission, Role};
use clinicflow_store::repo::admin::Scope;
use clinicflow_store::repo::leave::{self, HolidayIn, LeaveIn, TypeIn};
use clinicflow_store::repo::payroll::{self, AdvanceIn, DocumentIn, ProfileIn};
use clinicflow_store::repo::{accounts, attendance as att, reports};
use clinicflow_store::{now_ms, today};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/my/leave", get(my_leave).post(ask))
        .route("/my/leave/{id}/cancel", post(take_back))
        .route("/my/slips", get(my_slips))
        .route("/my/slips/{run}", get(my_slip))
        .route("/staff-people", get(everyone))
        .route("/staff-leave", get(board))
        .route("/staff-leave/waiting", get(waiting))
        .route("/staff-leave/give", post(give))
        .route("/staff-leave/{id}/decide", post(decide))
        .route("/staff-leave/{id}/cancel", post(cancel))
        .route("/staff-leave/types", get(types).post(save_type))
        .route("/staff-leave/holidays", get(holidays).post(add_holiday))
        .route("/staff-leave/holidays/{id}/remove", post(remove_holiday))
        .route("/staff-roster", get(roster).post(set_day))
        .route("/staff-roster/copy", post(copy_week))
        .route("/staff-records/{id}", get(record).post(save_record))
        .route("/staff-records/{id}/bank", get(bank))
        .route("/staff-records/{id}/documents", post(save_document))
        .route("/staff-records/{id}/documents/{doc}/remove", post(remove_document))
        .route("/salary", get(runs).post(begin))
        .route("/salary/people", get(people))
        .route("/salary/accounts", get(pay_from))
        .route("/salary/people/{id}/pay", post(set_pay))
        .route("/salary/people/{id}/advance", post(advance))
        .route("/salary/advances/{id}/cancel", post(cancel_advance))
        .route("/salary/{id}", get(run))
        .route("/salary/{id}/adjust", post(adjust))
        .route("/salary/{id}/approve", post(approve))
        .route("/salary/{id}/pay", post(pay))
        .route("/salary/{id}/cancel", post(cancel_run))
        .route("/salary/{id}/slips/{user}", get(slip))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// The ClinicFlow team helping as someone never asks for that person.
fn themself(a: &Auth) -> Result<(), ApiError> {
    if a.user.helper.is_some() { Err(ApiError::forbidden("Only the person can do this")) } else { Ok(()) }
}

async fn manager(a: &Auth, p: Permission) -> Result<Scope, ApiError> {
    a.module("hrm")?;
    a.require(p)?;
    Ok(att::scope(&a.db, &a.user.id).await?)
}

/// Kept online only: these tables are never copied to clinic PCs.
async fn online(a: &Auth) -> Result<(), ApiError> {
    if clinicflow_store::sync::is_node(&a.db).await? {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "online_only",
            "Staff records and salary are kept online only. Open ClinicFlow in the browser to see them.",
        ));
    }
    Ok(())
}

async fn records(a: &Auth) -> Result<Scope, ApiError> {
    let s = manager(a, Permission::HrmStaff).await?;
    online(a).await?;
    Ok(s)
}

/// A salary run is for the whole company, so it takes someone who sees every clinic.
async fn salary(a: &Auth) -> Result<(), ApiError> {
    a.module("hrm")?;
    a.require(Permission::HrmPayroll)?;
    online(a).await?;
    if reports::clinics_of(&a.db, &a.user.id).await?.is_some() {
        let scope = att::scope(&a.db, &a.user.id).await?;
        att::check_whole_company(&a.db, &scope).await.map_err(|_| ApiError::forbidden("Salaries are for all clinics together. Ask a company admin."))?;
    }
    Ok(())
}

async fn my_leave(a: Auth) -> ApiResult<Json<Value>> {
    a.module("hrm")?;
    ok(leave::mine(&a.db, &a.user.id, now_ms()).await?)
}

async fn ask(a: Auth, Json(b): Json<LeaveIn>) -> ApiResult<Json<Value>> {
    a.module("hrm")?;
    themself(&a)?;
    ok(json!({"id": leave::ask(&a.db, &a.user.id, &b, now_ms()).await?}))
}

async fn take_back(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.module("hrm")?;
    themself(&a)?;
    leave::cancel(&a.db, None, &a.user.id, &id, now_ms()).await?;
    ok(true)
}

/// Empty on a clinic PC, where salaries are not kept.
async fn my_slips(a: Auth) -> ApiResult<Json<Value>> {
    a.module("hrm")?;
    // Someone's salary is theirs and the salary office's: not for the ClinicFlow team helping them.
    themself(&a)?;
    ok(payroll::my_slips(&a.db, &a.user.id).await?)
}

async fn my_slip(State(s): State<AppState>, a: Auth, Path(run): Path<String>) -> ApiResult<Json<Value>> {
    a.module("hrm")?;
    themself(&a)?;
    let (name, bytes) = payroll::slip(&a.db, &run, &a.user.id, true).await?;
    paper_link(&s, &a.tenant.slug, name, bytes)
}

/// Names to choose from, for whoever manages any part of this.
async fn everyone(a: Auth) -> ApiResult<Json<Value>> {
    let p = if a.can(Permission::HrmLeave) { Permission::HrmLeave } else { Permission::HrmStaff };
    let s = manager(&a, p).await?;
    let v: Vec<Value> = att::shift_board(&a.db, &s, now_ms()).await?.people.into_iter().map(|p| json!({"id": p.id, "name": p.name, "role": p.role})).collect();
    ok(v)
}

async fn board(a: Auth) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    ok(leave::board(&a.db, &s, now_ms()).await?)
}

async fn waiting(a: Auth) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    ok(leave::open_count(&a.db, &s).await?)
}

#[derive(Deserialize)]
struct Give {
    user_id: String,
    #[serde(flatten)]
    leave: LeaveIn,
}

async fn give(a: Auth, Json(b): Json<Give>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    ok(leave::give(&a.db, &s, &a.user.id, &b.user_id, &b.leave, now_ms()).await?)
}

#[derive(Deserialize)]
struct Answer {
    yes: bool,
    #[serde(default)]
    note: String,
}

async fn decide(a: Auth, Path(id): Path<String>, Json(b): Json<Answer>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    ok(leave::decide(&a.db, &s, &a.user.id, &id, b.yes, &b.note, now_ms()).await?)
}

async fn cancel(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    leave::cancel(&a.db, Some(&s), &a.user.id, &id, now_ms()).await?;
    ok(true)
}

async fn types(a: Auth) -> ApiResult<Json<Value>> {
    manager(&a, Permission::HrmLeave).await?;
    let mut tx = a.db.begin().await?;
    let v = leave::types(&mut tx).await?;
    tx.rollback().await?;
    ok(v)
}

async fn save_type(a: Auth, Json(b): Json<TypeIn>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    att::check_whole_company(&a.db, &s).await?;
    let mut tx = a.db.begin().await?;
    let id = leave::save_type(&mut tx, &b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

#[derive(Deserialize)]
struct Year {
    #[serde(default)]
    year: String,
}

async fn holidays(a: Auth, Query(q): Query<Year>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    let year = if q.year.len() == 4 { q.year } else { today()[..4].to_owned() };
    ok(leave::holidays(&a.db, &s, &year).await?)
}

async fn add_holiday(a: Auth, Json(b): Json<HolidayIn>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    ok(json!({"id": leave::add_holiday(&a.db, &s, &b).await?}))
}

async fn remove_holiday(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmLeave).await?;
    leave::remove_holiday(&a.db, &s, &id, now_ms()).await?;
    ok(true)
}

#[derive(Deserialize)]
struct Week {
    from: String,
}

async fn roster(a: Auth, Query(q): Query<Week>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmAttendance).await?;
    ok(att::roster(&a.db, &s, &q.from, now_ms()).await?)
}

#[derive(Deserialize)]
struct SetDay {
    user_id: String,
    day: String,
    what: String,
}

async fn set_day(a: Auth, Json(b): Json<SetDay>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmAttendance).await?;
    leave::set_day(&a.db, &s, &b.user_id, &b.day, &b.what, now_ms()).await?;
    ok(true)
}

async fn copy_week(a: Auth, Json(b): Json<Week>) -> ApiResult<Json<Value>> {
    let s = manager(&a, Permission::HrmAttendance).await?;
    ok(json!({"copied": leave::copy_week(&a.db, &s, &b.from, now_ms()).await?}))
}

async fn record(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let s = records(&a).await?;
    ok(payroll::record(&a.db, &s, &id).await?)
}

async fn save_record(State(st): State<AppState>, a: Auth, Path(id): Path<String>, Json(b): Json<ProfileIn>) -> ApiResult<Json<Value>> {
    let s = records(&a).await?;
    payroll::save_record(&a.db, st.tenants.sealer(), &s, &id, &b).await?;
    ok(true)
}

/// The full account number: only for those who pay salaries, and never for the ClinicFlow team.
async fn bank(State(st): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let s = records(&a).await?;
    a.require(Permission::HrmPayroll)?;
    themself(&a)?;
    ok(payroll::bank(&a.db, st.tenants.sealer(), &s, &id).await?)
}

async fn save_document(a: Auth, Path(id): Path<String>, Json(b): Json<DocumentIn>) -> ApiResult<Json<Value>> {
    let s = records(&a).await?;
    payroll::save_document(&a.db, &s, &id, &b).await?;
    ok(true)
}

async fn remove_document(a: Auth, Path((id, doc)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let s = records(&a).await?;
    payroll::remove_document(&a.db, &s, &id, &doc).await?;
    ok(true)
}

async fn runs(a: Auth) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    ok(payroll::runs(&a.db).await?)
}

#[derive(Deserialize)]
struct Month {
    month: String,
}

async fn begin(a: Auth, Json(b): Json<Month>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    ok(json!({"id": payroll::begin(&a.db, &b.month, &a.user.id, now_ms()).await?}))
}

async fn people(a: Auth) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    ok(payroll::people(&a.db).await?)
}

async fn pay_from(a: Auth) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    let mut tx = a.db.begin().await?;
    let v: Vec<Value> = accounts::all(&mut tx).await?.into_iter().filter(|x| x.is_active == 1).map(|x| json!({"id": x.id, "name": x.name})).collect();
    tx.rollback().await?;
    ok(v)
}

#[derive(Deserialize)]
struct SetPay {
    from_month: String,
    pay: Pay,
}

async fn set_pay(a: Auth, Path(id): Path<String>, Json(b): Json<SetPay>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    if id == a.user.id && !a.user.role_list().contains(&Role::CompanyAdmin) {
        return Err(ApiError::forbidden("Someone else has to set your own salary"));
    }
    payroll::set_pay(&a.db, &id, &b.from_month, &b.pay, &a.user.id).await?;
    ok(true)
}

async fn advance(a: Auth, Path(id): Path<String>, Json(b): Json<AdvanceIn>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    payroll::give_advance(&a.db, &id, &b, &a.user.id, now_ms()).await?;
    ok(true)
}

async fn cancel_advance(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    payroll::cancel_advance(&a.db, &id).await?;
    ok(true)
}

async fn run(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    ok(payroll::page(&a.db, &id, now_ms()).await?)
}

#[derive(Deserialize)]
struct Adjust {
    user_id: String,
    amount: i64,
    #[serde(default)]
    note: String,
}

async fn adjust(a: Auth, Path(id): Path<String>, Json(b): Json<Adjust>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    payroll::adjust(&a.db, &id, &b.user_id, b.amount, &b.note, now_ms()).await?;
    ok(true)
}

#[derive(Deserialize)]
struct Approve {
    total: i64,
}

async fn approve(a: Auth, Path(id): Path<String>, Json(b): Json<Approve>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    let company_admin = a.user.role_list().contains(&Role::CompanyAdmin);
    payroll::approve(&a.db, &id, &a.user.id, company_admin, b.total, now_ms()).await?;
    ok(true)
}

#[derive(Deserialize)]
struct PayOut {
    account: String,
    day: String,
}

async fn pay(a: Auth, Path(id): Path<String>, Json(b): Json<PayOut>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    payroll::pay(&a.db, &id, &b.account, &b.day, &a.user.id, now_ms()).await?;
    ok(true)
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn cancel_run(a: Auth, Path(id): Path<String>, Json(b): Json<Reason>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    payroll::cancel(&a.db, &id, &b.reason, &a.user.id).await?;
    ok(true)
}

async fn slip(State(s): State<AppState>, a: Auth, Path((id, user)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    salary(&a).await?;
    let (name, bytes) = payroll::slip(&a.db, &id, &user, false).await?;
    paper_link(&s, &a.tenant.slug, name, bytes)
}
