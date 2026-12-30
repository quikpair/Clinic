//! The queue, TVs and kiosks (mock-up docs/mockups/queue-tv-kiosk.html, port step 4).
//! Staff: `/queue…`, `/devices…`. Paired devices send `X-Device-Key: <company>.<secret>`: `/device/tv`, `/device/kiosk/…`.

use super::bookings::{Verify, company_any, phone_code, ticket_phone, verify_phone};
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::attendance as att;
use clinicflow_store::repo::queue::{self as q, Device, DoctorStatus, NewDevice};
use clinicflow_store::repo::{bookings as bk, doctors, patients};
use clinicflow_store::{Db, Tenant};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/queue", get(board))
        .route("/queue/mine", get(mine))
        .route("/queue/{id}/call-next", post(call_next))
        .route("/queue/{id}/doctor-status", post(doctor_status))
        .route("/queue/tokens/{id}/recall", post(recall))
        .route("/queue/tokens/{id}/not-here", post(not_here))
        .route("/queue/tokens/{id}/start", post(start))
        .route("/queue/tokens/{id}/done", post(done))
        .route("/queue/tokens/{id}/urgent", post(urgent))
        .route("/queue/tokens/{id}/cancel", post(cancel))
        .route("/devices", get(devices).post(add_device))
        .route("/devices/{id}/kiosk", post(kiosk_rules))
        .route("/devices/{id}/tv", post(tv_rules))
        .route("/devices/{id}/code", post(new_code))
        .route("/devices/{id}/remove", post(remove_device))
        .route("/devices/pair", post(pair))
        .route("/device/tv", get(tv))
        .route("/device/attendance", get(attendance))
        .route("/device/attendance/press", post(attendance_press))
        .route("/device/kiosk", get(kiosk_info))
        .route("/device/live", get(tv_live))
        .route("/device/kiosk/otp", post(kiosk_otp))
        .route("/device/kiosk/verify", post(kiosk_verify))
        .route("/device/kiosk/check-in", post(kiosk_check_in))
        .route("/device/kiosk/doctors", get(kiosk_doctors))
        .route("/device/kiosk/walk-in", post(kiosk_walk_in))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn see(a: &Auth) -> Result<(), ApiError> {
    a.module("reception")?;
    a.require(Permission::PatientsView)
}

/// Calling patients: reception (check-in) or the doctor (finishes visits).
fn act(a: &Auth) -> Result<(), ApiError> {
    see(a)?;
    if a.can(Permission::EncountersCheckIn) || a.can(Permission::EncountersFinish) { Ok(()) } else { Err(ApiError::forbidden("You cannot call patients")) }
}

/// The module a screen belongs to.
fn module_of(kind: &str) -> &'static str {
    if kind == "attendance" { "hrm" } else { "reception" }
}

fn devices_admin(a: &Auth) -> Result<(), ApiError> {
    a.module("reception").or_else(|_| a.module("hrm"))?;
    if a.is_admin() || a.user.roles.iter().any(|r| r == "tv_manager") { Ok(()) } else { Err(ApiError::forbidden("Only admins add TVs and kiosks")) }
}

#[derive(Deserialize)]
struct BoardQ {
    #[serde(default)]
    clinic: Option<String>,
}

async fn board(a: Auth, Query(b): Query<BoardQ>) -> ApiResult<Json<Value>> {
    see(&a)?;
    let clinic = b.clinic.or_else(|| a.user.clinic_id.clone()).filter(|c| !c.is_empty());
    Ok(Json(json!({"data": q::board(&a.db, clinic.as_deref(), &[]).await?, "can_call": act(&a).is_ok()})))
}

async fn mine(a: Auth) -> ApiResult<Json<Value>> {
    see(&a)?;
    let d = doctors::doctor_of_user(&a.db, &a.user.id).await?.ok_or_else(|| ApiError::invalid("Your login is not linked to a doctor"))?;
    Ok(Json(json!({"data": q::of_doctor(&a.db, &d.id).await?, "doctor": d.name})))
}

async fn call_next(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::call_next(&a.db, &id, Some(&a.user.id)).await?)
}

async fn doctor_status(a: Auth, Path(id): Path<String>, Json(s): Json<DoctorStatus>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::set_doctor_status(&a.db, &id, &s).await?)
}

async fn recall(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::recall(&a.db, &id, Some(&a.user.id)).await?)
}

async fn not_here(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::not_here(&a.db, &id).await?)
}

async fn start(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::start(&a.db, &id, Some(&a.user.id)).await?)
}

async fn done(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::done(&a.db, &id, Some(&a.user.id)).await?)
}

#[derive(Deserialize)]
struct Urgent {
    urgent: bool,
}

async fn urgent(a: Auth, Path(id): Path<String>, Json(u): Json<Urgent>) -> ApiResult<Json<Value>> {
    act(&a)?;
    ok(q::set_urgent(&a.db, &id, u.urgent).await?)
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(r): Json<Reason>) -> ApiResult<Json<Value>> {
    act(&a)?;
    a.require(Permission::EncountersCheckIn)?;
    ok(q::cancel(&a.db, &id, &r.reason, Some(&a.user.id)).await?)
}

// ---------------------------------------------------------------- devices (Settings › Devices)

fn six_digits() -> String {
    format!("{:06}", rand::random::<u32>() % 1_000_000)
}

async fn devices(a: Auth) -> ApiResult<Json<Value>> {
    devices_admin(&a)?;
    let list: Vec<Value> = q::devices(&a.db, None)
        .await?
        .into_iter()
        .map(|d| {
            let mut v = json!(d);
            v["tv"] = if d.kind == "tv" { json!(d.tv_rules()) } else { Value::Null };
            v["kiosk"] = if d.kind == "kiosk" { json!(d.rules()) } else { Value::Null };
            v
        })
        .collect();
    ok(list)
}

async fn add_device(State(s): State<AppState>, a: Auth, Json(d): Json<NewDevice>) -> ApiResult<Json<Value>> {
    devices_admin(&a)?;
    a.module(module_of(&d.kind))?;
    clinicflow_store::plans::room(s.tenants.control(), &a.tenant, &a.db, "screens").await?;
    let (dev, code) = q::add_device(&a.db, &d, &six_digits(), Some(&a.user.id)).await?;
    Ok(Json(json!({"data": dev, "code": code, "company": a.tenant.slug})))
}

async fn kiosk_rules(a: Auth, Path(id): Path<String>, Json(r): Json<q::KioskRules>) -> ApiResult<Json<Value>> {
    devices_admin(&a)?;
    ok(q::set_kiosk_rules(&a.db, &id, &r).await?)
}

async fn tv_rules(a: Auth, Path(id): Path<String>, Json(r): Json<q::TvRules>) -> ApiResult<Json<Value>> {
    devices_admin(&a)?;
    ok(q::set_tv_rules(&a.db, &id, &r).await?)
}

async fn new_code(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    devices_admin(&a)?;
    let code = six_digits();
    let dev = q::new_code(&a.db, &id, &code).await?;
    Ok(Json(json!({"data": dev, "code": code, "company": a.tenant.slug})))
}

async fn remove_device(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    devices_admin(&a)?;
    q::remove_device(&a.db, &id).await?;
    ok(json!({"removed": true}))
}

#[derive(Deserialize)]
struct Pair {
    company: String,
    code: String,
}

/// A TV or kiosk types its company and code once; it keeps the key it gets back.
async fn pair(State(s): State<AppState>, Json(p): Json<Pair>) -> ApiResult<Json<Value>> {
    let (t, db) = match company_any(&s, &p.company, "reception").await {
        Ok(found) => found,
        Err(_) => company_any(&s, &p.company, "hrm").await?,
    };
    let secret = hex::encode(rand::random::<[u8; 24]>());
    let d = q::pair(&db, &p.code, &secret).await?;
    Ok(Json(json!({"key": format!("{}.{secret}", t.slug), "device": d, "company": t.name})))
}

async fn device(s: &AppState, h: &HeaderMap, kind: &str) -> Result<(Tenant, Db, Device), ApiError> {
    let gone = || ApiError::new(StatusCode::UNAUTHORIZED, "device_unpaired", "This screen is not paired. Pair it again in Settings › Devices.");
    let key = h.get("x-device-key").and_then(|v| v.to_str().ok()).ok_or_else(gone)?;
    let (slug, secret) = key.split_once('.').ok_or_else(gone)?;
    let (t, db) = company_any(s, slug, module_of(kind)).await.map_err(|_| gone())?;
    let d = q::device_by_secret(&db, secret).await.map_err(|_| gone())?;
    if d.kind != kind {
        return Err(gone());
    }
    Ok((t, db, d))
}

async fn attendance(State(s): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (_, db, d) = device(&s, &h, "attendance").await?;
    Ok(Json(json!({"clinic": d.clinic_name, "people": att::at_screen(&db, &d.clinic_id).await?})))
}

#[derive(Deserialize)]
struct PinPress {
    user_id: String,
    pin: String,
    what: att::Press,
}

async fn attendance_press(State(s): State<AppState>, h: HeaderMap, Json(b): Json<PinPress>) -> ApiResult<Json<Value>> {
    let (_, db, d) = device(&s, &h, "attendance").await?;
    let now = clinicflow_store::now_ms();
    att::press_at_screen(&db, &d.clinic_id, &b.user_id, &b.pin, b.what, now).await?;
    Ok(Json(json!({"at": now})))
}

async fn tv(State(s): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (t, db, d) = device(&s, &h, "tv").await?;
    Ok(Json(
        json!({"company": t.name, "clinic": d.clinic_name, "name": d.name, "ticker": d.tv_rules().ticker, "columns": q::tv(&db, &d).await?, "now": clinicflow_store::now_ms()}),
    ))
}

async fn tv_live(State(s): State<AppState>, h: HeaderMap, Query(q): Query<super::Since>) -> ApiResult<Json<Value>> {
    let (_, db, _) = device(&s, &h, "tv").await?;
    Ok(super::changes(&db, &q).await)
}

async fn kiosk_info(State(s): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (t, _, d) = device(&s, &h, "kiosk").await?;
    Ok(Json(json!({"company": t.name, "clinic": d.clinic_name, "name": d.name, "rules": d.rules()})))
}

#[derive(Deserialize)]
struct Phone {
    phone: String,
}

async fn kiosk_otp(State(s): State<AppState>, h: HeaderMap, Json(p): Json<Phone>) -> ApiResult<Json<Value>> {
    let (t, db, _) = device(&s, &h, "kiosk").await?;
    phone_code(&s, &t, &db, &p.phone, "Please see the front desk to check in.").await
}

async fn kiosk_verify(State(s): State<AppState>, h: HeaderMap, Json(v): Json<Verify>) -> ApiResult<Json<Value>> {
    let (t, db, d) = device(&s, &h, "kiosk").await?;
    let (ticket, phone) = verify_phone(&s, &t, &db, &v).await?;
    let people: Vec<Value> = if d.rules().walk_ins {
        patients::by_phone(&db, &phone)
            .await?
            .into_iter()
            .map(|p| json!({"id": p.id, "name": q::private_name(&patients::shown_name(&p.name)), "age": p.age, "gender": p.gender}))
            .collect()
    } else {
        vec![]
    };
    Ok(Json(json!({"ticket": ticket, "people": people, "bookings": bk::today_for_phone(&db, &phone, &d.clinic_id).await?})))
}

#[derive(Deserialize)]
struct KioskCheckIn {
    ticket: String,
    appointment_id: String,
}

async fn kiosk_check_in(State(s): State<AppState>, h: HeaderMap, Json(k): Json<KioskCheckIn>) -> ApiResult<Json<Value>> {
    let (t, db, d) = device(&s, &h, "kiosk").await?;
    let phone = ticket_phone(&s, &t.slug, &k.ticket)?;
    let mine = bk::today_for_phone(&db, &phone, &d.clinic_id).await?;
    if !mine.iter().any(|a| a.id == k.appointment_id) {
        return Err(ApiError::invalid("Please see the front desk to check in."));
    }
    let (_, e) = bk::check_in(&db, &k.appointment_id, None).await?;
    placed(&db, &e).await
}

/// The answer to both ways of checking in: a token, or "pay first".
async fn placed(db: &Db, e: &clinicflow_store::repo::encounters::EncounterRow) -> ApiResult<Json<Value>> {
    if e.status == "planned" {
        return Ok(Json(json!({"pay_first": true})));
    }
    Ok(Json(json!({"place": q::place_of(db, &e.id).await?})))
}

async fn kiosk_doctors(State(s): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let (_, db, d) = device(&s, &h, "kiosk").await?;
    ok(if d.rules().walk_ins { q::kiosk_doctors(&db, &d).await? } else { vec![] })
}

#[derive(Deserialize)]
struct KioskWalkIn {
    ticket: String,
    #[serde(flatten)]
    who: q::WalkIn,
}

async fn kiosk_walk_in(State(s): State<AppState>, h: HeaderMap, Json(k): Json<KioskWalkIn>) -> ApiResult<Json<Value>> {
    let (t, db, d) = device(&s, &h, "kiosk").await?;
    let phone = ticket_phone(&s, &t.slug, &k.ticket)?;
    placed(&db, &q::walk_in(&db, &d, &phone, &k.who).await?).await
}
