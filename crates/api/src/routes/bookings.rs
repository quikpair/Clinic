//! Bookings (mock-up docs/mockups/bookings.html): the desk (reception, booking operators, admins) and online
//! booking for patients at `/book/<company>` with a phone code.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_notify::config::Driver;
use clinicflow_store::repo::bookings::{self as bk, BookInput, BulkInput, Move, OnlineBook, RequestInput, WaitInput};
use clinicflow_store::repo::{closures, encounters, patients};
use clinicflow_store::{Db, Tenant};
use serde::Deserialize;
use serde_json::{Value, json};

/// A phone that passed its code may book for 30 minutes.
const TICKET_SECONDS: i64 = 30 * 60;

/// Online booking: a phone that passed its code (kept in memory; a restart asks for a new code).
#[derive(Clone)]
pub struct Ticket {
    pub tenant: String,
    pub phone: String,
    pub expires_at: i64,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/bookings", get(day).post(book))
        .route("/bookings/availability", get(availability))
        .route("/bookings/bulk-cancel/preview", post(bulk_preview))
        .route("/bookings/bulk-cancel", post(bulk_cancel))
        .route("/bookings/{id}", get(one))
        .route("/bookings/{id}/confirm", post(confirm))
        .route("/bookings/{id}/no-show", post(no_show))
        .route("/bookings/{id}/cancel", post(cancel))
        .route("/bookings/{id}/reschedule", post(reschedule))
        .route("/bookings/{id}/check-in", post(check_in))
        .route("/waitlist", get(waitlist).post(add_waiting))
        .route("/waitlist/{id}/remove", post(remove_waiting))
        .route("/booking-requests", get(requests).post(ask))
        .route("/booking-requests/{id}/decline", post(decline))
        .route("/public/{slug}", get(public_info))
        .route("/public/{slug}/availability", get(public_availability))
        .route("/public/{slug}/otp", post(public_otp))
        .route("/public/{slug}/verify", post(public_verify))
        .route("/public/{slug}/book", post(public_book))
        .route("/public/{slug}/cancel", post(public_cancel))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn see(a: &Auth) -> Result<(), ApiError> {
    a.module("booking")?;
    a.require(Permission::PatientsView)
}

fn change(a: &Auth) -> Result<(), ApiError> {
    a.module("booking")?;
    a.require(Permission::BookingsManage)
}

#[derive(Deserialize)]
struct DayQ {
    date: Option<String>,
    clinic: Option<String>,
    doctor: Option<String>,
}

fn pick(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// A day's bookings with the counts above the list, and the doctors to filter by.
async fn day(a: Auth, Query(q): Query<DayQ>) -> ApiResult<Json<Value>> {
    see(&a)?;
    let date = pick(&q.date).map(String::from).unwrap_or_else(clinicflow_store::today);
    let clinic = pick(&q.clinic).or(a.user.clinic_id.as_deref());
    Ok(Json(json!({
        "data": bk::day_list(&a.db, clinic, &date, pick(&q.doctor)).await?,
        "date": date,
        "closed": match clinic {
            Some(c) => closures::on_day(&a.db, c, &date).await?,
            None => vec![],
        },
        "summary": bk::summary(&a.db, clinic).await?,
        "doctors": encounters::practitioners(&a.db, clinic).await?,
        "can_change": a.can(Permission::BookingsManage),
    })))
}

#[derive(Deserialize)]
struct AvailQ {
    doctor: String,
    clinic: String,
    date: String,
}

async fn availability(a: Auth, Query(q): Query<AvailQ>) -> ApiResult<Json<Value>> {
    see(&a)?;
    ok(bk::availability(&a.db, &q.doctor, &q.clinic, &q.date).await?)
}

async fn book(a: Auth, Json(b): Json<BookInput>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::book(&a.db, &b, Some(&a.user.id)).await?)
}

async fn one(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    see(&a)?;
    Ok(Json(json!({"data": bk::get(&a.db, &id).await?, "history": bk::history_of(&a.db, &id).await?})))
}

async fn confirm(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::mark(&a.db, &id, "confirmed", Some(&a.user.id)).await?)
}

async fn no_show(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::mark(&a.db, &id, "no_show", Some(&a.user.id)).await?)
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(r): Json<Reason>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::cancel(&a.db, &id, &r.reason, Some(&a.user.id)).await?)
}

async fn reschedule(a: Auth, Path(id): Path<String>, Json(m): Json<Move>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::reschedule(&a.db, &id, &m, Some(&a.user.id)).await?)
}

async fn check_in(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.module("booking")?;
    a.require(Permission::EncountersCheckIn)?;
    let (b, e) = bk::check_in(&a.db, &id, Some(&a.user.id)).await?;
    Ok(Json(json!({"data": b, "encounter": e})))
}

async fn bulk_preview(a: Auth, Json(b): Json<BulkInput>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::bulk_preview(&a.db, &b).await?)
}

async fn bulk_cancel(a: Auth, Json(b): Json<BulkInput>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::bulk_cancel(&a.db, &b, Some(&a.user.id)).await?)
}

#[derive(Deserialize)]
struct ClinicQ {
    clinic: Option<String>,
}

async fn waitlist(a: Auth, Query(q): Query<ClinicQ>) -> ApiResult<Json<Value>> {
    see(&a)?;
    ok(bk::waitlist(&a.db, pick(&q.clinic).or(a.user.clinic_id.as_deref())).await?)
}

async fn add_waiting(a: Auth, Json(w): Json<WaitInput>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::add_waiting(&a.db, &w, Some(&a.user.id)).await?)
}

async fn remove_waiting(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    change(&a)?;
    bk::remove_waiting(&a.db, &id).await?;
    ok(true)
}

async fn requests(a: Auth, Query(q): Query<ClinicQ>) -> ApiResult<Json<Value>> {
    see(&a)?;
    ok(bk::requests(&a.db, pick(&q.clinic).or(a.user.clinic_id.as_deref())).await?)
}

async fn ask(a: Auth, Json(r): Json<RequestInput>) -> ApiResult<Json<Value>> {
    change(&a)?;
    ok(bk::ask(&a.db, &r, "reception").await?)
}

async fn decline(a: Auth, Path(id): Path<String>, Json(r): Json<Reason>) -> ApiResult<Json<Value>> {
    change(&a)?;
    bk::decline(&a.db, &id, &r.reason, Some(&a.user.id)).await?;
    ok(true)
}

// ---------------------------------------------------------------- online booking (no sign-in)

async fn company(s: &AppState, slug: &str) -> Result<(Tenant, Db), ApiError> {
    company_any(s, slug, "booking").await
}

/// An active company with this module (no sign-in: online booking, TVs, kiosks).
pub(crate) async fn company_any(s: &AppState, slug: &str, module: &str) -> Result<(Tenant, Db), ApiError> {
    let missing = || ApiError::new(StatusCode::NOT_FOUND, "not_found", "This page does not exist");
    let t = s.tenants.by_slug(slug.trim().to_lowercase().as_str()).await.map_err(|_| missing())?;
    if t.status != "active" || !t.has_module(module) {
        return Err(missing());
    }
    let db = s.tenants.db(&t).await?;
    Ok((t, db))
}

async fn public_info(State(s): State<AppState>, Path(slug): Path<String>) -> ApiResult<Json<Value>> {
    let (t, db) = company(&s, &slug).await?;
    Ok(Json(json!({"name": t.name, "doctors": bk::online_doctors(&db).await?, "today": clinicflow_store::today()})))
}

async fn public_availability(State(s): State<AppState>, Path(slug): Path<String>, Query(q): Query<AvailQ>) -> ApiResult<Json<Value>> {
    let (_, db) = company(&s, &slug).await?;
    let d = bk::online_doctors(&db).await?;
    let doc = d.iter().find(|x| x.id == q.doctor && x.clinic_id == q.clinic).ok_or_else(|| ApiError::invalid("This doctor cannot be booked online"))?;
    let last = clinicflow_domain::booking::add_days(&clinicflow_store::today(), doc.booking_window_days.max(1)).unwrap_or_default();
    if q.date > last {
        return ok(clinicflow_domain::booking::Day::default());
    }
    ok(bk::availability(&db, &q.doctor, &q.clinic, &q.date).await?)
}

#[derive(Deserialize)]
struct Phone {
    phone: String,
}

async fn public_otp(State(s): State<AppState>, Path(slug): Path<String>, Json(p): Json<Phone>) -> ApiResult<Json<Value>> {
    let (t, db) = company(&s, &slug).await?;
    phone_code(&s, &t, &db, &p.phone, "Online booking codes cannot be sent yet. Please call the clinic.").await
}

/// The page shows codes only for the made-up demo clinic; everywhere else a code must reach the phone.
pub(crate) fn shows_codes(s: &AppState, t: &Tenant) -> bool {
    t.slug == "demo" && s.whatsapp.cfg.driver == Driver::Fake
}

/// Send a 6-digit code to a phone by WhatsApp (online booking, kiosk). `closed` is said when it cannot be sent.
pub(crate) async fn phone_code(s: &AppState, t: &Tenant, db: &Db, phone: &str, closed: &str) -> ApiResult<Json<Value>> {
    let unavailable = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "otp_unavailable", closed);
    let demo = shows_codes(s, t);
    if !demo && !s.whatsapp.can_send_codes(db).await? {
        return Err(unavailable());
    }
    let code = format!("{:06}", rand::random::<u32>() % 1_000_000);
    bk::otp_send(db, phone, &code).await?;
    if demo {
        return Ok(Json(json!({"sent": true, "test_code": code})));
    }
    s.whatsapp.send_code(db, &patients::normalize_phone(phone), &code).await.map_err(|e| {
        tracing::warn!("phone code not sent: {e}");
        unavailable()
    })?;
    Ok(Json(json!({"sent": true})))
}

#[derive(Deserialize)]
pub(crate) struct Verify {
    phone: String,
    code: String,
}

fn tickets(s: &AppState) -> Result<std::sync::MutexGuard<'_, std::collections::HashMap<String, Ticket>>, ApiError> {
    s.tickets.lock().map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "tickets", "Try again"))
}

async fn public_verify(State(s): State<AppState>, Path(slug): Path<String>, Json(v): Json<Verify>) -> ApiResult<Json<Value>> {
    let (t, db) = company(&s, &slug).await?;
    let (ticket, phone) = verify_phone(&s, &t, &db, &v).await?;
    let people: Vec<Value> = patients::by_phone(&db, &phone).await?.into_iter().map(|p| json!({"id": p.id, "name": p.name})).collect();
    Ok(Json(json!({"ticket": ticket, "patients": people})))
}

/// Check the phone's code; the phone may then act for 30 minutes with the ticket returned.
pub(crate) async fn verify_phone(s: &AppState, t: &Tenant, db: &Db, v: &Verify) -> Result<(String, String), ApiError> {
    let phone = bk::otp_verify(db, &v.phone, &v.code).await?;
    let ticket = hex::encode(rand::random::<[u8; 24]>());
    let now = clinicflow_store::now_ms();
    let mut all = tickets(s)?;
    all.retain(|_, t| t.expires_at > now);
    all.insert(ticket.clone(), Ticket { tenant: t.slug.clone(), phone: phone.clone(), expires_at: now + TICKET_SECONDS * 1000 });
    Ok((ticket, phone))
}

pub(crate) fn ticket_phone(s: &AppState, tenant: &str, ticket: &str) -> Result<String, ApiError> {
    let now = clinicflow_store::now_ms();
    tickets(s)?
        .get(ticket)
        .filter(|t| t.tenant == tenant && t.expires_at > now)
        .map(|t| t.phone.clone())
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "code_expired", "Please enter your mobile number again"))
}

#[derive(Deserialize)]
struct PublicBook {
    ticket: String,
    #[serde(flatten)]
    b: OnlineBook,
}

async fn public_book(State(s): State<AppState>, Path(slug): Path<String>, Json(p): Json<PublicBook>) -> ApiResult<Json<Value>> {
    let (t, db) = company(&s, &slug).await?;
    let phone = ticket_phone(&s, &t.slug, &p.ticket)?;
    let a = bk::book_online(&db, &phone, &p.b).await?;
    ok(json!({
        "id": a.id, "appointment_no": a.appointment_no, "starts_at": a.starts_at, "token": a.token, "doctor_name": a.doctor_name,
        "clinic_name": a.clinic_name, "patient_name": a.patient_name, "status": a.status,
    }))
}

#[derive(Deserialize)]
struct PublicCancel {
    ticket: String,
    id: String,
}

async fn public_cancel(State(s): State<AppState>, Path(slug): Path<String>, Json(p): Json<PublicCancel>) -> ApiResult<Json<Value>> {
    let (t, db) = company(&s, &slug).await?;
    let phone = ticket_phone(&s, &t.slug, &p.ticket)?;
    let a = bk::cancel_online(&db, &phone, &p.id).await?;
    ok(json!({"id": a.id, "status": a.status}))
}
