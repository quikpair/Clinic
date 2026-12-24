//! Bookings (mock-up docs/mockups/bookings.html, port step 3): free times from the doctor's hours and time off,
//! booking by time slot or token session, confirm / check in / no-show / cancel / reschedule, the waitlist (freed
//! times are offered to it), booking requests, cancelling a doctor's morning or day at once, and online booking
//! with a phone code. Tables follow today's ClinicFlow (`appointments`, `appointment_status_history`,
//! `appointment_waitlist`, `booking_requests`, `appointment_cancellation_batches`, `public_booking_otps`).
//! An appointment is a planned time; check-in turns it into a visit and a queue token (Today).

use super::lab::V;
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::booking::{self, Block, Day};
use clinicflow_domain::booking_steps::Answer;
use clinicflow_domain::numbering;
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Bookings that hold their time (not cancelled or moved).
const ACTIVE: &str = "status NOT IN ('cancelled', 'rescheduled')";

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// The clinic time now, `(YYYY-MM-DD, HH:MM)` (India time, as [`today`]).
pub fn now_local() -> (String, String) {
    let ms = now_ms();
    let secs = (ms / 1000 + 19_800).rem_euclid(86_400);
    (crate::db::day_of(ms), format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60))
}

fn part_range(part: &str) -> Option<(&'static str, &'static str)> {
    Some(match part {
        "morning" => ("00:00", "12:00"),
        "afternoon" => ("12:00", "16:00"),
        "evening" => ("16:00", "23:59"),
        "day" => ("00:00", "23:59"),
        _ => return None,
    })
}

// ---------------------------------------------------------------- free times

#[derive(sqlx::FromRow)]
struct WeekRow {
    start_time: String,
    end_time: String,
    booking_mode: String,
    slot_minutes: i64,
    max_bookings: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct ExRow {
    #[sqlx(rename = "type")]
    kind: String,
    starts_at: String,
    ends_at: String,
    slot_minutes: Option<i64>,
}

/// Free times of a doctor at a clinic on a day. Past days have none; today's past times are not offered.
pub async fn availability(db: &Db, doctor_id: &str, clinic_id: &str, date: &str) -> Result<Day> {
    let wd = booking::weekday(date).ok_or_else(|| StoreError::Invalid("Choose a date".into()))?;
    let (today, now) = now_local();
    if date < today.as_str() {
        return Ok(Day::default());
    }
    let week: Vec<WeekRow> = sqlx::query_as(&db.sql(
        "SELECT start_time, end_time, booking_mode, slot_minutes, max_bookings FROM practitioner_schedules \
         WHERE practitioner_id = ? AND clinic_id = ? AND weekday = ? AND is_active = 1 AND deleted_at IS NULL",
    ))
    .bind(doctor_id)
    .bind(clinic_id)
    .bind(wd)
    .fetch_all(db.pool())
    .await?;
    let ex: Vec<ExRow> = sqlx::query_as(&db.sql(
        "SELECT type, starts_at, ends_at, slot_minutes FROM schedule_exceptions WHERE practitioner_id = ? AND (clinic_id IS NULL OR clinic_id = ?) \
         AND starts_at <= ? AND ends_at >= ? AND deleted_at IS NULL",
    ))
    .bind(doctor_id)
    .bind(clinic_id)
    .bind(format!("{date}T23:59"))
    .bind(format!("{date}T00:00"))
    .fetch_all(db.pool())
    .await?;
    let mut sessions: Vec<booking::Session> = week
        .into_iter()
        .map(|w| booking::Session { start: w.start_time, end: w.end_time, mode: w.booking_mode, minutes: w.slot_minutes, max: w.max_bookings })
        .collect();
    let mut blocks = Vec::new();
    // Cut a period to this day.
    let cut = |at: &str, start: bool| -> String {
        let (d, t) = at.split_once('T').unwrap_or((at, "00:00"));
        if d == date {
            t.to_owned()
        } else if start {
            "00:00".into()
        } else {
            "23:59".into()
        }
    };
    for e in ex {
        let (a, b) = (cut(&e.starts_at, true), cut(&e.ends_at, false));
        if e.kind == "extra" {
            sessions.push(booking::Session { start: a, end: b, mode: "slot".into(), minutes: e.slot_minutes.unwrap_or(10), max: None });
        } else {
            blocks.push(Block { start: a, end: b });
        }
    }
    let closures = super::closures::on_day(db, clinic_id, date).await?;
    for c in &closures {
        blocks.push(Block { start: cut(&c.starts_at, true), end: cut(&c.ends_at, false) });
    }
    let taken: Vec<String> = sqlx::query_scalar(&db.sql(&format!(
        "SELECT starts_at FROM appointments WHERE practitioner_id = ? AND starts_at >= ? AND starts_at <= ? AND token_number IS NULL AND {ACTIVE} AND deleted_at IS NULL"
    )))
    .bind(doctor_id)
    .bind(format!("{date}T00:00"))
    .bind(format!("{date}T23:59"))
    .fetch_all(db.pool())
    .await?;
    let taken: Vec<String> = taken.into_iter().filter_map(|s| s.split_once('T').map(|(_, t)| t.to_owned())).collect();
    let tokens: Vec<(String, i64, i64)> = sqlx::query_as(&db.sql(&format!(
        "SELECT token_session_starts_at, CAST(COUNT(*) AS BIGINT), CAST(COALESCE(MAX(token_number), 0) AS BIGINT) FROM appointments \
         WHERE practitioner_id = ? AND clinic_id = ? AND token_session_starts_at >= ? AND token_session_starts_at <= ? AND token_number IS NOT NULL AND {ACTIVE} AND deleted_at IS NULL \
         GROUP BY token_session_starts_at"
    )))
    .bind(doctor_id)
    .bind(clinic_id)
    .bind(format!("{date}T00:00"))
    .bind(format!("{date}T23:59"))
    .fetch_all(db.pool())
    .await?;
    let tokens: Vec<(String, i64, i64)> = tokens.into_iter().filter_map(|(s, n, h)| s.split_once('T').map(|(_, t)| (t.to_owned(), n, h))).collect();
    let day = booking::day(&sessions, &blocks, &taken, &tokens, (date == today).then_some(now.as_str()));
    Ok(Day { closed: closures.into_iter().next().map(|c| c.reason), ..day })
}

// ---------------------------------------------------------------- appointments

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Appointment {
    pub id: String,
    pub appointment_no: String,
    pub clinic_id: String,
    pub clinic_name: String,
    pub practitioner_id: String,
    pub doctor_name: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub phone: Option<String>,
    pub gender: Option<String>,
    #[serde(skip)]
    pub birth_date: Option<String>,
    #[sqlx(skip)]
    pub age: Option<i64>,
    pub starts_at: String,
    pub ends_at: String,
    pub token_number: Option<i64>,
    pub token_marker: Option<String>,
    /// `E4` for a token booking, else None.
    #[sqlx(skip)]
    pub token: Option<String>,
    pub status: String,
    pub source: String,
    pub visit_type: String,
    pub notes: Option<String>,
    pub cancellation_reason: Option<String>,
    pub encounter_id: Option<String>,
    pub created_at: i64,
    /// While it waits for its payment: the time is kept until then (Unix ms).
    pub hold_expires_at: Option<i64>,
    /// The bill made with the booking, and what was paid on it.
    #[serde(skip)]
    pub invoice_id: Option<String>,
    pub paid_in_advance: Option<i64>,
    #[serde(skip)]
    pub intake_answers: Option<String>,
    /// What the patient answered while booking.
    #[sqlx(skip)]
    pub answers: Vec<Answer>,
}

const ROW: &str = "SELECT a.id, a.appointment_no, a.clinic_id, c.name AS clinic_name, a.practitioner_id, d.name AS doctor_name, a.patient_id, \
    p.full_name AS patient_name, p.mrn, p.phone_e164 AS phone, p.gender, p.birth_date, a.starts_at, a.ends_at, a.token_number, a.token_marker, a.status, a.source, \
    a.visit_type, a.notes, a.cancellation_reason, a.encounter_id, a.created_at, a.hold_expires_at, a.invoice_id, a.intake_answers, \
    (SELECT i.amount_paid - i.amount_refunded FROM invoices i WHERE i.id = a.invoice_id) AS paid_in_advance \
    FROM appointments a JOIN patients p ON p.id = a.patient_id JOIN practitioners d ON d.id = a.practitioner_id JOIN clinics c ON c.id = a.clinic_id";

pub(crate) fn answers_of(json: Option<&str>) -> Vec<Answer> {
    json.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
}

fn finish(mut a: Appointment) -> Appointment {
    a.age = a.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
    a.patient_name = super::patients::shown_name(&a.patient_name);
    a.answers = answers_of(a.intake_answers.as_deref());
    a.token = a.token_number.map(|n| format!("{}{n}", a.token_marker.as_deref().unwrap_or("")));
    a
}

pub async fn get(db: &Db, id: &str) -> Result<Appointment> {
    let r: Option<Appointment> = sqlx::query_as(&db.sql(&format!("{ROW} WHERE a.id = ? AND a.deleted_at IS NULL"))).bind(id).fetch_optional(db.pool()).await?;
    r.map(finish).ok_or_else(|| StoreError::NotFound)
}

pub(crate) async fn get_tx(tx: &mut Tx, id: &str) -> Result<Appointment> {
    let q = tx.sql(&format!("{ROW} WHERE a.id = ?"));
    Ok(finish(sqlx::query_as(&q).bind(id).fetch_one(&mut *tx.tx).await?))
}

/// A day's bookings, in time order (token bookings at their session's start, then by token).
pub async fn day_list(db: &Db, clinic_id: Option<&str>, date: &str, doctor_id: Option<&str>) -> Result<Vec<Appointment>> {
    let rows: Vec<Appointment> = sqlx::query_as(&db.sql(&format!(
        "{ROW} WHERE a.starts_at >= ? AND a.starts_at <= ? AND a.status <> 'rescheduled' AND a.deleted_at IS NULL \
         AND (? IS NULL OR a.clinic_id = ?) AND (? IS NULL OR a.practitioner_id = ?) ORDER BY a.starts_at, a.token_number, a.created_at"
    )))
    .bind(format!("{date}T00:00"))
    .bind(format!("{date}T23:59"))
    .bind(clinic_id)
    .bind(clinic_id)
    .bind(doctor_id)
    .bind(doctor_id)
    .fetch_all(db.pool())
    .await?;
    Ok(rows.into_iter().map(finish).collect())
}

/// A patient's bookings from today on.
pub async fn upcoming_of(db: &Db, patient_id: &str) -> Result<Vec<Appointment>> {
    let rows: Vec<Appointment> = sqlx::query_as(&db.sql(&format!(
        "{ROW} WHERE a.patient_id = ? AND a.starts_at >= ? AND a.status IN ('booked', 'confirmed') AND a.deleted_at IS NULL ORDER BY a.starts_at"
    )))
    .bind(patient_id)
    .bind(format!("{}T00:00", today()))
    .fetch_all(db.pool())
    .await?;
    Ok(rows.into_iter().map(finish).collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    /// Upcoming bookings (from now) not yet confirmed.
    pub unconfirmed: i64,
    pub waitlist: i64,
    pub requests: i64,
    /// Bookings made this month (the plan's monthly appointments).
    pub this_month: i64,
}

pub async fn summary(db: &Db, clinic_id: Option<&str>) -> Result<Summary> {
    let (d, t) = now_local();
    let count = |q: String| {
        let q = db.sql(&q);
        async move {
            let n: i64 = sqlx::query_scalar(&q).bind(clinic_id).bind(clinic_id).fetch_one(db.pool()).await?;
            Ok::<i64, StoreError>(n)
        }
    };
    let unconfirmed: i64 = sqlx::query_scalar(&db.sql(
        "SELECT CAST(COUNT(*) AS BIGINT) FROM appointments WHERE status = 'booked' AND starts_at >= ? AND (? IS NULL OR clinic_id = ?) AND deleted_at IS NULL",
    ))
    .bind(format!("{d}T{t}"))
    .bind(clinic_id)
    .bind(clinic_id)
    .fetch_one(db.pool())
    .await?;
    let this_month: i64 = sqlx::query_scalar(
        &db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM appointments WHERE counted_in_usage_period = ? AND (? IS NULL OR clinic_id = ?) AND deleted_at IS NULL"),
    )
    .bind(&d[..7])
    .bind(clinic_id)
    .bind(clinic_id)
    .fetch_one(db.pool())
    .await?;
    Ok(Summary {
        unconfirmed,
        waitlist: count(
            "SELECT CAST(COUNT(*) AS BIGINT) FROM appointment_waitlist WHERE status IN ('waiting', 'offered') AND (? IS NULL OR clinic_id = ?) AND deleted_at IS NULL".into(),
        )
        .await?,
        requests: count(
            "SELECT CAST(COUNT(*) AS BIGINT) FROM booking_requests WHERE status = 'requested' AND (? IS NULL OR clinic_id = ?) AND deleted_at IS NULL".into(),
        )
        .await?,
        this_month,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BookInput {
    pub patient_id: String,
    #[serde(alias = "doctor_id")]
    pub practitioner_id: String,
    pub clinic_id: String,
    pub date: String,
    /// A time slot `HH:MM`…
    #[serde(default)]
    pub time: Option<String>,
    /// …or the start `HH:MM` of a token session.
    #[serde(default)]
    pub session: Option<String>,
    /// new | follow_up
    #[serde(default)]
    pub visit_type: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// The same key twice books once (a double tap, a retried request).
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Giving a time to a booking request.
    #[serde(default)]
    pub request_id: Option<String>,
    /// Booking a patient from the waitlist.
    #[serde(default)]
    pub waitlist_id: Option<String>,
    /// Wait for a payment this many minutes before it counts as booked.
    #[serde(skip)]
    pub hold_minutes: Option<i64>,
    #[serde(skip)]
    pub answers: Vec<Answer>,
}

async fn history(tx: &mut Tx, id: &str, from: Option<&str>, to: &str, user: Option<&str>, reason: Option<&str>) -> Result<()> {
    let hid = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO appointment_status_history (id, appointment_id, from_status, to_status, actor_user_id, reason, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&hid)
    .bind(id)
    .bind(from)
    .bind(to)
    .bind(user)
    .bind(reason)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("appointment_status_history", &hid, "insert", &json!({"appointment_id": id, "to": to})).await
}

/// Check the time is free and the doctor books here, then book inside `tx`. `source`: reception, public_web…
pub(crate) async fn book_in(
    db: &Db,
    tx: &mut Tx,
    b: &BookInput,
    source: &str,
    user: Option<&str>,
    rescheduled_from: Option<&str>,
    online_only: bool,
) -> Result<String> {
    if let Some(k) = clean(&b.idempotency_key) {
        let q = tx.sql("SELECT id FROM appointments WHERE idempotency_key = ? AND deleted_at IS NULL");
        let found: Option<String> = sqlx::query_scalar(&q).bind(&k).fetch_optional(&mut *tx.tx).await?;
        if let Some(id) = found {
            return Ok(id);
        }
    }
    let q = tx.sql(
        "SELECT pc.department_id, pc.is_bookable_online, pc.booking_window_days FROM practitioner_clinics pc JOIN practitioners p ON p.id = pc.practitioner_id \
         WHERE pc.practitioner_id = ? AND pc.clinic_id = ? AND pc.is_active = 1 AND pc.deleted_at IS NULL AND p.status = 'active' AND p.deleted_at IS NULL",
    );
    let pc: Option<(Option<String>, i64, i64)> = sqlx::query_as(&q).bind(&b.practitioner_id).bind(&b.clinic_id).fetch_optional(&mut *tx.tx).await?;
    let (department, online, window) = pc.ok_or_else(|| StoreError::Invalid("The doctor does not consult at that clinic".into()))?;
    if online_only && online != 1 {
        return Err(StoreError::Invalid("This doctor cannot be booked online".into()));
    }
    if online_only && booking::add_days(&today(), window.max(1)).is_some_and(|last| b.date > last) {
        return Err(StoreError::Invalid(format!("Online booking is open for the next {window} days")));
    }
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM patients WHERE id = ? AND deleted_at IS NULL AND status = 'active'");
    let n: i64 = sqlx::query_scalar(&q).bind(&b.patient_id).fetch_one(&mut *tx.tx).await?;
    if n == 0 {
        return Err(StoreError::Invalid("Choose the patient".into()));
    }
    let day = availability(db, &b.practitioner_id, &b.clinic_id, &b.date).await?;
    let date = b.date.as_str();
    let (starts, ends, token, marker, sess) = match (clean(&b.time), clean(&b.session)) {
        (Some(t), _) => {
            let slot = day.slots.iter().find(|s| s.time == t).ok_or_else(|| StoreError::Invalid("That time is not in the doctor's hours".into()))?;
            if !slot.free {
                return Err(StoreError::Conflict(format!("{t} has just been booked. Choose another time.")));
            }
            // Someone booking the same time at this moment (the free times were read outside this transaction).
            let q = tx.sql(&format!(
                "SELECT CAST(COUNT(*) AS BIGINT) FROM appointments WHERE practitioner_id = ? AND starts_at = ? AND token_number IS NULL AND {ACTIVE} AND deleted_at IS NULL"
            ));
            let n: i64 = sqlx::query_scalar(&q).bind(&b.practitioner_id).bind(format!("{date}T{t}")).fetch_one(&mut *tx.tx).await?;
            if n > 0 {
                return Err(StoreError::Conflict(format!("{t} has just been booked. Choose another time.")));
            }
            (format!("{date}T{t}"), format!("{date}T{}", slot.end), None, None, None)
        }
        (None, Some(s)) => {
            let ts = day.tokens.iter().find(|x| x.start == s).ok_or_else(|| StoreError::Invalid("No token session at that time".into()))?;
            if !ts.open {
                return Err(StoreError::Conflict("This token session is full or closed. Choose another day.".into()));
            }
            let q = tx.sql(&format!(
                "SELECT CAST(COALESCE(MAX(token_number), 0) AS BIGINT) FROM appointments WHERE practitioner_id = ? AND clinic_id = ? AND token_session_starts_at = ? AND {ACTIVE} AND deleted_at IS NULL"
            ));
            let high: i64 = sqlx::query_scalar(&q).bind(&b.practitioner_id).bind(&b.clinic_id).bind(format!("{date}T{s}")).fetch_one(&mut *tx.tx).await?;
            if ts.left.is_some() && high >= ts.booked + ts.left.unwrap_or(0) {
                return Err(StoreError::Conflict("This token session is full. Choose another day.".into()));
            }
            (
                format!("{date}T{s}"),
                format!("{date}T{}", ts.end),
                Some(high + 1),
                Some(ts.marker.clone()),
                Some((format!("{date}T{s}"), format!("{date}T{}", ts.end))),
            )
        }
        _ => return Err(StoreError::Invalid("Choose a time".into())),
    };
    let visit = match b.visit_type.as_deref() {
        Some("follow_up") => "follow_up",
        _ => "new",
    };
    let status = if b.hold_minutes.is_some() { "pending_payment" } else { "booked" };
    let id = clinicflow_domain::new_id();
    let no = tx.issue_number(numbering::APPOINTMENT, &b.clinic_id).await?;
    let now = now_ms();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO appointments (id, appointment_no, clinic_id, department_id, practitioner_id, patient_id, starts_at, ends_at, token_number, token_marker, \
         token_session_starts_at, token_session_ends_at, source, visit_type, booked_by_user_id, idempotency_key, notes, rescheduled_from_id, \
         counted_in_usage_period, created_at, version, updated_at, updated_by_device, status, hold_expires_at, intake_answers) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?)",
    ))
    .bind(&id)
    .bind(&no)
    .bind(&b.clinic_id)
    .bind(department)
    .bind(&b.practitioner_id)
    .bind(&b.patient_id)
    .bind(&starts)
    .bind(&ends)
    .bind(token)
    .bind(marker)
    .bind(sess.as_ref().map(|s| s.0.clone()))
    .bind(sess.as_ref().map(|s| s.1.clone()))
    .bind(source)
    .bind(visit)
    .bind(user)
    .bind(clean(&b.idempotency_key))
    .bind(clean(&b.notes))
    .bind(rescheduled_from)
    // A moved booking is still the same booking: it does not count twice.
    .bind(if rescheduled_from.is_some() { None } else { Some(today()[..7].to_owned()) })
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .bind(status)
    .bind(b.hold_minutes.map(|m| now + m * 60_000))
    .bind((!b.answers.is_empty()).then(|| json!(b.answers).to_string()))
    .execute(&mut *tx.tx)
    .await?;
    tx.log("appointments", &id, "insert", &json!({"appointment_no": no, "patient_id": b.patient_id, "starts_at": starts, "source": source})).await?;
    history(tx, &id, None, status, user, None).await?;
    super::patients::link_clinic(tx, &b.patient_id, &b.clinic_id).await?;
    if let Some(r) = clean(&b.request_id) {
        set_request(tx, &r, "confirmed", Some(&id), None, user).await?;
    }
    if let Some(w) = clean(&b.waitlist_id) {
        set_waitlist(tx, &w, "booked", Some(&id)).await?;
    }
    Ok(id)
}

/// Book from the desk.
pub async fn book(db: &Db, b: &BookInput, user: Option<&str>) -> Result<Appointment> {
    let mut tx = db.begin().await?;
    let id = book_in(db, &mut tx, b, "reception", user, None, false).await?;
    let a = get_tx(&mut tx, &id).await?;
    tell_patient(&mut tx, &a, "appointment.booked").await?;
    tx.commit().await?;
    Ok(a)
}

pub(crate) async fn set_status(tx: &mut Tx, a: &Appointment, to: &str, user: Option<&str>, reason: Option<&str>) -> Result<()> {
    if !booking::can_move(&a.status, to) {
        return Err(StoreError::Conflict(format!("This booking is {} — it cannot be changed now", a.status.replace('_', " "))));
    }
    let at = |s: &str| if s == to { Some(now_ms()) } else { None };
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "UPDATE appointments SET status = ?, confirmed_at = COALESCE(?, confirmed_at), cancelled_at = COALESCE(?, cancelled_at), checked_in_at = COALESCE(?, checked_in_at), \
         completed_at = COALESCE(?, completed_at), cancellation_reason = COALESCE(?, cancellation_reason), version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    ))
    .bind(to)
    .bind(at("confirmed"))
    .bind(at("cancelled"))
    .bind(at("checked_in"))
    .bind(at("completed"))
    .bind(if to == "cancelled" { reason } else { None })
    .bind(hlc)
    .bind(dev)
    .bind(&a.id)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("appointments", &a.id, "update", &json!({"status": to})).await?;
    history(tx, &a.id, Some(&a.status), to, user, reason).await?;
    if matches!(to, "cancelled" | "no_show")
        && let Some(bill) = &a.invoice_id
    {
        let not_told = a.paid_in_advance.unwrap_or(0);
        if not_told == 0 {
            // Its open payment link stops with the next look at the gateway: nothing is due any more.
            void_unpaid(tx, bill, if to == "cancelled" { "Booking cancelled" } else { "Did not come" }).await?;
        } else if to == "cancelled" {
            let title = format!("Cancelled booking was paid: {}", a.patient_name);
            let body = format!("{} was paid in advance for {}. Refund it from the bill.", clinicflow_domain::Paise(not_told), a.appointment_no);
            notifications::notify_clinic(tx, &[Role::BillingStaff, Role::Accountant], &a.clinic_id, user, "booking.paid_cancelled", &title, &body, "/bills")
                .await?;
        }
    }
    Ok(())
}

/// Void a booking's bill nobody has paid anything on.
async fn void_unpaid(tx: &mut Tx, bill: &str, why: &str) -> Result<()> {
    let open: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM invoices WHERE id = ? AND status = 'issued' AND amount_paid = 0"))
        .bind(bill)
        .fetch_one(&mut *tx.tx)
        .await?;
    if open > 0 { super::bills::void(tx, bill, why).await } else { Ok(()) }
}

/// Confirm, or mark a no-show.
pub async fn mark(db: &Db, id: &str, to: &str, user: Option<&str>) -> Result<Appointment> {
    if !matches!(to, "confirmed" | "no_show") {
        return Err(StoreError::Invalid("Confirm or No-show".into()));
    }
    let a = get(db, id).await?;
    if to == "no_show" && a.starts_at.get(..10).is_some_and(|d| d > today().as_str()) {
        return Err(StoreError::Invalid("A booking for a later day cannot be a no-show".into()));
    }
    let mut tx = db.begin().await?;
    set_status(&mut tx, &a, to, user, None).await?;
    let a = get_tx(&mut tx, id).await?;
    if to == "confirmed" {
        tell_patient(&mut tx, &a, "appointment.confirmed").await?;
    }
    tx.commit().await?;
    Ok(a)
}

/// Mark patients who never came as no-shows (today's 2 hours after the time; for tokens, once the session has ended
/// too). Not when the clinic was closed, nor when the patient saw that doctor without checking the booking in.
/// While a clinic PC is offline its check-ins are not known here, so its bookings wait until it has synced, for at
/// most 3 days.
pub async fn mark_missed(db: &Db, now: i64) -> Result<usize> {
    use super::reminders::local;
    const HOUR: i64 = 3_600_000;
    let seen: Option<i64> =
        sqlx::query_scalar(&db.sql("SELECT MIN(COALESCE(last_seen_at, created_at)) FROM sync_nodes WHERE status = 'active'")).fetch_one(db.pool()).await?;
    let known = seen.map_or(now, |s| s.min(now));
    let ids: Vec<String> = sqlx::query_scalar(&db.sql(
        "SELECT a.id FROM appointments a WHERE a.status IN ('booked', 'confirmed') AND a.deleted_at IS NULL \
         AND ((a.starts_at < ? AND (a.token_session_ends_at IS NULL OR a.token_session_ends_at < ?)) OR a.starts_at < ?) \
         AND NOT EXISTS (SELECT 1 FROM encounters e WHERE e.patient_id = a.patient_id AND e.clinic_id = a.clinic_id AND e.practitioner_id = a.practitioner_id \
            AND e.visit_date = SUBSTR(a.starts_at, 1, 10) AND e.status <> 'cancelled' AND e.deleted_at IS NULL) \
         ORDER BY a.starts_at",
    ))
    .bind(local(known - 2 * HOUR))
    .bind(local(known))
    .bind(local(now - 72 * HOUR))
    .fetch_all(db.pool())
    .await?;
    let mut n = 0;
    for id in ids {
        let mut tx = db.begin().await?;
        let a = get_tx(&mut tx, &id).await?;
        if !booking::can_move(&a.status, "no_show") || super::closures::covers(&mut tx, &a.clinic_id, &a.starts_at).await? {
            continue;
        }
        set_status(&mut tx, &a, "no_show", None, Some("Not checked in")).await?;
        tx.commit().await?;
        n += 1;
    }
    Ok(n)
}

/// Offer a freed time to the first patient waiting for that doctor (or any doctor) on that day and part of day.
pub(crate) async fn offer_freed(tx: &mut Tx, a: &Appointment) -> Result<()> {
    let date = &a.starts_at[..10];
    let time = a.starts_at.get(11..16).unwrap_or("00:00");
    let part = booking::part(time);
    if super::closures::covers(tx, &a.clinic_id, &a.starts_at).await? {
        return Ok(());
    }
    let q = tx.sql(
        "SELECT w.id, p.full_name FROM appointment_waitlist w JOIN patients p ON p.id = w.patient_id WHERE w.clinic_id = ? AND w.status = 'waiting' \
         AND (w.practitioner_id IS NULL OR w.practitioner_id = ?) AND w.preferred_from <= ? AND w.preferred_to >= ? AND (w.preferred_time = 'any' OR w.preferred_time = ?) \
         AND w.patient_id <> ? AND w.deleted_at IS NULL ORDER BY w.created_at LIMIT 1",
    );
    let first: Option<(String, String)> =
        sqlx::query_as(&q).bind(&a.clinic_id).bind(&a.practitioner_id).bind(date).bind(date).bind(part).bind(&a.patient_id).fetch_optional(&mut *tx.tx).await?;
    let Some((wid, name)) = first else { return Ok(()) };
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "UPDATE appointment_waitlist SET status = 'offered', offered_starts_at = ?, offered_at = ?, practitioner_id = COALESCE(practitioner_id, ?), \
         version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    ))
    .bind(&a.starts_at)
    .bind(now_ms())
    .bind(&a.practitioner_id)
    .bind(hlc)
    .bind(dev)
    .bind(&wid)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("appointment_waitlist", &wid, "update", &json!({"status": "offered", "offered_starts_at": a.starts_at})).await?;
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::Receptionist),
            clinic_id: Some(&a.clinic_id),
            kind: "booking.waitlist_offer",
            title: format!("A time is free for {}", super::patients::shown_name(&name)),
            body: format!("{} with {} — book it from the waitlist.", a.starts_at.replace('T', " "), a.doctor_name),
            action_url: Some("/bookings".into()),
            urgent: false,
        },
    )
    .await?;
    Ok(())
}

/// Cancel a booking. The time is offered to the waitlist.
pub async fn cancel(db: &Db, id: &str, reason: &str, user: Option<&str>) -> Result<Appointment> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Choose why it is cancelled".into()));
    }
    let a = get(db, id).await?;
    let mut tx = db.begin().await?;
    set_status(&mut tx, &a, "cancelled", user, Some(reason)).await?;
    if a.token_number.is_none() {
        offer_freed(&mut tx, &a).await?;
    }
    let a = get_tx(&mut tx, id).await?;
    tell_patient(&mut tx, &a, "appointment.cancelled").await?;
    tx.commit().await?;
    Ok(a)
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Move {
    pub date: String,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    /// Another doctor (default: the same).
    #[serde(default)]
    pub practitioner_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Move a booking: a new booking at the new time (same number of bookings this month), the old one "rescheduled".
pub async fn reschedule(db: &Db, id: &str, m: &Move, user: Option<&str>) -> Result<Appointment> {
    let a = get(db, id).await?;
    if !booking::can_move(&a.status, "rescheduled") {
        return Err(StoreError::Conflict(format!("This booking is {} — it cannot be moved", a.status.replace('_', " "))));
    }
    let b = BookInput {
        patient_id: a.patient_id.clone(),
        practitioner_id: clean(&m.practitioner_id).unwrap_or_else(|| a.practitioner_id.clone()),
        clinic_id: a.clinic_id.clone(),
        date: m.date.clone(),
        time: m.time.clone(),
        session: m.session.clone(),
        visit_type: Some(a.visit_type.clone()),
        notes: a.notes.clone(),
        ..Default::default()
    };
    let mut tx = db.begin().await?;
    set_status(&mut tx, &a, "rescheduled", user, clean(&m.reason).as_deref()).await?;
    let new_id = book_in(db, &mut tx, &b, &a.source, user, Some(&a.id), false).await?;
    if a.token_number.is_none() {
        offer_freed(&mut tx, &a).await?;
    }
    carry(&mut tx, &a, &new_id).await?;
    let n = get_tx(&mut tx, &new_id).await?;
    tell_patient(&mut tx, &n, "appointment.rescheduled").await?;
    tx.commit().await?;
    Ok(n)
}

/// The moved booking keeps the answers and what was paid.
async fn carry(tx: &mut Tx, from: &Appointment, to: &str) -> Result<()> {
    if from.invoice_id.is_none() && from.intake_answers.is_none() {
        return Ok(());
    }
    let cols = [("invoice_id", V::T(from.invoice_id.as_deref())), ("intake_answers", V::T(from.intake_answers.as_deref()))];
    super::lab::update(tx, "appointments", to, &cols).await?;
    sqlx::query(&tx.sql("UPDATE appointment_payments SET appointment_id = ? WHERE appointment_id = ?")).bind(to).bind(&from.id).execute(&mut *tx.tx).await?;
    Ok(())
}

/// Check in a booking: the visit and queue token (Today), with the doctor's fee (follow-up fee for a follow-up).
pub async fn check_in(db: &Db, id: &str, user: Option<&str>) -> Result<(Appointment, super::encounters::EncounterRow)> {
    let a = get(db, id).await?;
    if a.starts_at.get(..10) != Some(today().as_str()) {
        return Err(StoreError::Invalid("Only today's bookings can be checked in".into()));
    }
    let mut tx = db.begin().await?;
    set_status(&mut tx, &a, "checked_in", user, None).await?;
    let c = super::encounters::CheckIn {
        patient_id: a.patient_id.clone(),
        practitioner_id: a.practitioner_id.clone(),
        clinic_id: Some(a.clinic_id.clone()),
        reason: a.notes.clone().unwrap_or_default(),
        pay_first: false,
        charges: vec![],
        follow_up: a.visit_type == "follow_up",
    };
    // Paid something in advance: that bill is the visit's. Nothing paid: the fee is billed as for everyone.
    let paid = a.invoice_id.as_deref().filter(|_| a.paid_in_advance.unwrap_or(0) > 0);
    if let (Some(bill), None) = (&a.invoice_id, paid) {
        void_unpaid(&mut tx, bill, "Billed at check-in").await?;
    }
    let e = super::encounters::check_in_billed(&mut tx, &c, user, paid).await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(
        &tx.sql("UPDATE encounters SET appointment_id = ?, type = 'appointment', version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"),
    )
    .bind(&a.id)
    .bind(hlc)
    .bind(&dev)
    .bind(&e.id)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("encounters", &e.id, "update", &json!({"appointment_id": a.id, "type": "appointment"})).await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql("UPDATE appointments SET encounter_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(&e.id)
        .bind(hlc)
        .bind(dev)
        .bind(&a.id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("appointments", &a.id, "update", &json!({"encounter_id": e.id})).await?;
    let a = get_tx(&mut tx, id).await?;
    tx.commit().await?;
    Ok((a, e))
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct HistoryRow {
    pub from_status: Option<String>,
    pub to_status: String,
    pub reason: Option<String>,
    pub user_name: Option<String>,
    pub created_at: i64,
}

pub async fn history_of(db: &Db, id: &str) -> Result<Vec<HistoryRow>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT h.from_status, h.to_status, h.reason, u.name AS user_name, h.created_at FROM appointment_status_history h LEFT JOIN users u ON u.id = h.actor_user_id \
         WHERE h.appointment_id = ? ORDER BY h.created_at",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?)
}

// ---------------------------------------------------------------- cancel bookings (a doctor's morning, day…)

#[derive(Debug, Clone, Deserialize)]
pub struct BulkInput {
    #[serde(alias = "doctor_id")]
    pub practitioner_id: String,
    pub clinic_id: String,
    pub date: String,
    /// morning | afternoon | evening | day
    pub part: String,
    #[serde(default)]
    pub reason: String,
    /// Stop new bookings for this time (blocked time on the doctor's calendar).
    #[serde(default)]
    pub block: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BulkPreview {
    pub cancel: Vec<Appointment>,
    /// Already at the clinic (checked in or done): left as they are.
    pub skipped: usize,
}

pub async fn bulk_preview(db: &Db, b: &BulkInput) -> Result<BulkPreview> {
    let (from, to) = part_range(&b.part).ok_or_else(|| StoreError::Invalid("Choose morning, afternoon, evening or whole day".into()))?;
    let all = day_list(db, Some(&b.clinic_id), &b.date, Some(&b.practitioner_id)).await?;
    let in_part: Vec<Appointment> = all
        .into_iter()
        .filter(|a| {
            let t = a.starts_at.get(11..16).unwrap_or("00:00");
            t >= from && (t < to || to == "23:59")
        })
        .collect();
    let skipped = in_part.iter().filter(|a| matches!(a.status.as_str(), "checked_in" | "completed")).count();
    Ok(BulkPreview { cancel: in_part.into_iter().filter(|a| matches!(a.status.as_str(), "booked" | "confirmed")).collect(), skipped })
}

#[derive(Debug, Clone, Serialize)]
pub struct BulkDone {
    pub cancelled: Vec<Appointment>,
    pub skipped: usize,
    pub blocked: bool,
}

pub async fn bulk_cancel(db: &Db, b: &BulkInput, user: Option<&str>) -> Result<BulkDone> {
    let reason = b.reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Write the reason patients will see.".into()));
    }
    let p = bulk_preview(db, b).await?;
    let (from, to) = part_range(&b.part).unwrap_or(("00:00", "23:59"));
    let mut tx = db.begin().await?;
    let batch = clinicflow_domain::new_id();
    let mut exception = None;
    if b.block {
        let eid = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        let kind = if b.part == "day" { "leave" } else { "blocked" };
        sqlx::query(&tx.sql(
            "INSERT INTO schedule_exceptions (id, practitioner_id, clinic_id, type, starts_at, ends_at, reason, created_by, created_at, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
        ))
        .bind(&eid)
        .bind(&b.practitioner_id)
        .bind(&b.clinic_id)
        .bind(kind)
        .bind(format!("{}T{from}", b.date))
        .bind(format!("{}T{to}", b.date))
        .bind(reason)
        .bind(user)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("schedule_exceptions", &eid, "insert", &json!({"practitioner_id": b.practitioner_id, "type": kind})).await?;
        exception = Some(eid);
    }
    for a in &p.cancel {
        set_status(&mut tx, a, "cancelled", user, Some(reason)).await?;
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql("UPDATE appointments SET cancellation_batch_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
            .bind(&batch)
            .bind(hlc)
            .bind(dev)
            .bind(&a.id)
            .execute(&mut *tx.tx)
            .await?;
        if !b.block && a.token_number.is_none() {
            offer_freed(&mut tx, a).await?;
        }
    }
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO appointment_cancellation_batches (id, clinic_id, practitioner_id, starts_at, ends_at, part, reason, block_time, schedule_exception_id, cancelled_count, \
         skipped_count, created_by, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&batch)
    .bind(&b.clinic_id)
    .bind(&b.practitioner_id)
    .bind(format!("{}T{from}", b.date))
    .bind(format!("{}T{to}", b.date))
    .bind(&b.part)
    .bind(reason)
    .bind(b.block as i64)
    .bind(exception)
    .bind(p.cancel.len() as i64)
    .bind(p.skipped as i64)
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("appointment_cancellation_batches", &batch, "insert", &json!({"cancelled": p.cancel.len()})).await?;
    let mut cancelled = Vec::new();
    for a in &p.cancel {
        let a = get_tx(&mut tx, &a.id).await?;
        tell_patient(&mut tx, &a, "appointment.cancelled").await?;
        cancelled.push(a);
    }
    tx.commit().await?;
    Ok(BulkDone { cancelled, skipped: p.skipped, blocked: b.block })
}

/// Bookings of a clinic in a period whose time is not over and whose patients have not reached yet.
pub(crate) async fn to_come(tx: &mut Tx, clinic_id: &str, from: &str, to: &str, now: &str) -> Result<Vec<Appointment>> {
    let q = tx.sql(&format!(
        "{ROW} WHERE a.clinic_id = ? AND a.starts_at >= ? AND a.starts_at < ? AND COALESCE(a.ends_at, a.starts_at) > ? AND a.status IN ('booked', 'confirmed') \
         AND a.deleted_at IS NULL ORDER BY a.starts_at, a.token_number"
    ));
    let rows: Vec<Appointment> = sqlx::query_as(&q).bind(clinic_id).bind(from).bind(to).bind(now).fetch_all(&mut *tx.tx).await?;
    Ok(rows.into_iter().map(finish).collect())
}

/// Cancel a booking and tell the patient, without offering its time to the waitlist.
pub(crate) async fn cancel_told(tx: &mut Tx, a: &Appointment, reason: &str, user: &str) -> Result<()> {
    set_status(tx, a, "cancelled", Some(user), Some(reason)).await?;
    tell_patient(tx, a, "appointment.cancelled").await
}

// ---------------------------------------------------------------- waitlist

#[derive(Debug, Clone, Deserialize)]
pub struct WaitInput {
    pub clinic_id: String,
    /// None: any doctor.
    #[serde(default, alias = "doctor_id")]
    pub practitioner_id: Option<String>,
    pub patient_id: String,
    pub from_date: String,
    #[serde(default)]
    pub to_date: Option<String>,
    /// any | morning | afternoon | evening
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Waiting {
    pub id: String,
    pub clinic_id: String,
    pub practitioner_id: Option<String>,
    pub doctor_name: Option<String>,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub phone: Option<String>,
    pub preferred_from: String,
    pub preferred_to: String,
    pub preferred_time: String,
    pub status: String,
    pub offered_starts_at: Option<String>,
    pub notes: Option<String>,
    pub created_at: i64,
}

async fn set_waitlist(tx: &mut Tx, id: &str, status: &str, appointment: Option<&str>) -> Result<()> {
    let (hlc, dev) = (tx.hlc(), tx.device());
    let n = sqlx::query(&tx.sql(
        "UPDATE appointment_waitlist SET status = ?, appointment_id = COALESCE(?, appointment_id), version = version + 1, updated_at = ?, updated_by_device = ? \
         WHERE id = ? AND status IN ('waiting', 'offered') AND deleted_at IS NULL",
    ))
    .bind(status)
    .bind(appointment)
    .bind(hlc)
    .bind(dev)
    .bind(id)
    .execute(&mut *tx.tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(StoreError::Conflict("This patient is no longer on the waitlist".into()));
    }
    tx.log("appointment_waitlist", id, "update", &json!({"status": status})).await
}

pub async fn add_waiting(db: &Db, w: &WaitInput, user: Option<&str>) -> Result<Waiting> {
    let from = w.from_date.trim();
    let to = clean(&w.to_date).or_else(|| booking::add_days(from, 6)).unwrap_or_else(|| from.to_owned());
    if booking::weekday(from).is_none() || booking::weekday(&to).is_none() || to.as_str() < from {
        return Err(StoreError::Invalid("Dates: From on or before To".into()));
    }
    let time = clean(&w.time).unwrap_or_else(|| "any".into());
    if !matches!(time.as_str(), "any" | "morning" | "afternoon" | "evening") {
        return Err(StoreError::Invalid("Any time, morning, afternoon or evening".into()));
    }
    let id = clinicflow_domain::new_id();
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO appointment_waitlist (id, clinic_id, practitioner_id, patient_id, preferred_from, preferred_to, preferred_time, status, notes, created_by, created_at, \
         version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, 'waiting', ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(&w.clinic_id)
    .bind(clean(&w.practitioner_id))
    .bind(&w.patient_id)
    .bind(from)
    .bind(&to)
    .bind(&time)
    .bind(clean(&w.notes))
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("appointment_waitlist", &id, "insert", &json!({"patient_id": w.patient_id})).await?;
    tx.commit().await?;
    waitlist(db, Some(&w.clinic_id)).await?.into_iter().find(|x| x.id == id).ok_or_else(|| StoreError::NotFound)
}

/// Patients waiting (or offered a time), oldest first; past wishes are left out.
pub async fn waitlist(db: &Db, clinic_id: Option<&str>) -> Result<Vec<Waiting>> {
    let mut rows: Vec<Waiting> = sqlx::query_as(&db.sql(
        "SELECT w.id, w.clinic_id, w.practitioner_id, d.name AS doctor_name, w.patient_id, p.full_name AS patient_name, p.mrn, p.phone_e164 AS phone, w.preferred_from, \
         w.preferred_to, w.preferred_time, w.status, w.offered_starts_at, w.notes, w.created_at FROM appointment_waitlist w JOIN patients p ON p.id = w.patient_id \
         LEFT JOIN practitioners d ON d.id = w.practitioner_id WHERE w.status IN ('waiting', 'offered') AND w.preferred_to >= ? AND (? IS NULL OR w.clinic_id = ?) \
         AND w.deleted_at IS NULL ORDER BY w.created_at",
    ))
    .bind(today())
    .bind(clinic_id)
    .bind(clinic_id)
    .fetch_all(db.pool())
    .await?;
    for r in &mut rows {
        r.patient_name = super::patients::shown_name(&r.patient_name);
    }
    Ok(rows)
}

pub async fn remove_waiting(db: &Db, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    set_waitlist(&mut tx, id, "cancelled", None).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- booking requests

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BookingRequest {
    pub id: String,
    pub clinic_id: String,
    pub practitioner_id: String,
    pub doctor_name: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub phone: Option<String>,
    pub preferred_date: String,
    pub period: String,
    pub source: String,
    pub status: String,
    pub created_at: i64,
    #[serde(skip)]
    pub intake_answers: Option<String>,
    #[sqlx(skip)]
    pub answers: Vec<Answer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RequestInput {
    pub clinic_id: String,
    #[serde(alias = "doctor_id")]
    pub practitioner_id: String,
    pub patient_id: String,
    pub preferred_date: String,
    /// any | morning | afternoon | evening
    #[serde(default)]
    pub period: Option<String>,
    #[serde(skip)]
    pub answers: Vec<Answer>,
}

/// A patient asks for a day (WhatsApp in step 8, or the desk); staff give the time.
pub async fn ask(db: &Db, r: &RequestInput, source: &str) -> Result<String> {
    if booking::weekday(&r.preferred_date).is_none() {
        return Err(StoreError::Invalid("Choose a date".into()));
    }
    let mut tx = db.begin().await?;
    let id = ask_in(&mut tx, r, source).await?;
    tx.commit().await?;
    Ok(id)
}

pub(crate) async fn ask_in(tx: &mut Tx, r: &RequestInput, source: &str) -> Result<String> {
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO booking_requests (id, clinic_id, practitioner_id, patient_id, preferred_date, period, status, source, created_at, version, updated_at, updated_by_device, intake_answers) \
         VALUES (?, ?, ?, ?, ?, ?, 'requested', ?, ?, 1, ?, ?, ?)",
    ))
    .bind(&id)
    .bind(&r.clinic_id)
    .bind(&r.practitioner_id)
    .bind(&r.patient_id)
    .bind(&r.preferred_date)
    .bind(clean(&r.period).unwrap_or_else(|| "any".into()))
    .bind(source)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .bind((!r.answers.is_empty()).then(|| json!(r.answers).to_string()))
    .execute(&mut *tx.tx)
    .await?;
    tx.log("booking_requests", &id, "insert", &json!({"patient_id": r.patient_id, "preferred_date": r.preferred_date})).await?;
    Ok(id)
}

pub async fn requests(db: &Db, clinic_id: Option<&str>) -> Result<Vec<BookingRequest>> {
    let mut rows: Vec<BookingRequest> = sqlx::query_as(&db.sql(
        "SELECT r.id, r.clinic_id, r.practitioner_id, d.name AS doctor_name, r.patient_id, p.full_name AS patient_name, p.mrn, p.phone_e164 AS phone, r.preferred_date, \
         r.period, r.source, r.status, r.created_at, r.intake_answers FROM booking_requests r JOIN patients p ON p.id = r.patient_id JOIN practitioners d ON d.id = r.practitioner_id \
         WHERE r.status = 'requested' AND (? IS NULL OR r.clinic_id = ?) AND r.deleted_at IS NULL ORDER BY r.preferred_date, r.created_at",
    ))
    .bind(clinic_id)
    .bind(clinic_id)
    .fetch_all(db.pool())
    .await?;
    for r in &mut rows {
        r.answers = answers_of(r.intake_answers.as_deref());
        r.patient_name = super::patients::shown_name(&r.patient_name);
    }
    Ok(rows)
}

async fn set_request(tx: &mut Tx, id: &str, status: &str, appointment: Option<&str>, reason: Option<&str>, user: Option<&str>) -> Result<()> {
    let (hlc, dev) = (tx.hlc(), tx.device());
    let n = sqlx::query(&tx.sql(
        "UPDATE booking_requests SET status = ?, appointment_id = ?, decline_reason = ?, handled_by = ?, handled_at = ?, version = version + 1, updated_at = ?, \
         updated_by_device = ? WHERE id = ? AND status = 'requested' AND deleted_at IS NULL",
    ))
    .bind(status)
    .bind(appointment)
    .bind(reason)
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .bind(id)
    .execute(&mut *tx.tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(StoreError::Conflict("This request has already been handled".into()));
    }
    tx.log("booking_requests", id, "update", &json!({"status": status})).await
}

pub async fn decline(db: &Db, id: &str, reason: &str, user: Option<&str>) -> Result<()> {
    let mut tx = db.begin().await?;
    set_request(&mut tx, id, "declined", None, clean(&Some(reason.to_owned())).as_deref(), user).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- online booking

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct OnlineDoctor {
    pub id: String,
    pub name: String,
    pub speciality: Option<String>,
    pub clinic_id: String,
    pub clinic_name: String,
    pub consultation_fee: Option<i64>,
    pub booking_window_days: i64,
}

/// Doctors that patients can book online.
pub async fn online_doctors(db: &Db) -> Result<Vec<OnlineDoctor>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT p.id, p.name, p.speciality, pc.clinic_id, c.name AS clinic_name, pc.consultation_fee, pc.booking_window_days FROM practitioners p \
         JOIN practitioner_clinics pc ON pc.practitioner_id = p.id JOIN clinics c ON c.id = pc.clinic_id WHERE p.status = 'active' AND p.deleted_at IS NULL \
         AND pc.is_active = 1 AND pc.is_bookable_online = 1 AND pc.deleted_at IS NULL ORDER BY c.name, p.name",
    ))
    .fetch_all(db.pool())
    .await?)
}

fn hash_code(phone: &str, code: &str) -> String {
    hex::encode(Sha256::digest(format!("{phone}:{code}").as_bytes()))
}

/// A 6-digit code for a phone, valid 10 minutes. At most 5 codes a phone an hour.
pub async fn otp_send(db: &Db, phone: &str, code: &str) -> Result<()> {
    let phone = super::patients::normalize_phone(phone);
    if phone.len() < 12 {
        return Err(StoreError::Invalid("Enter your mobile number".into()));
    }
    let now = now_ms();
    let recent: i64 = sqlx::query_scalar(&db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM public_booking_otps WHERE phone = ? AND created_at > ?"))
        .bind(&phone)
        .bind(now - 3_600_000)
        .fetch_one(db.pool())
        .await?;
    if recent >= 5 {
        return Err(StoreError::Conflict("Too many codes for this number. Try again in an hour.".into()));
    }
    sqlx::query(&db.sql("INSERT INTO public_booking_otps (id, phone, code_hash, attempts, expires_at, created_at) VALUES (?, ?, ?, 0, ?, ?)"))
        .bind(clinicflow_domain::new_id())
        .bind(&phone)
        .bind(hash_code(&phone, code))
        .bind(now + 600_000)
        .bind(now)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// Check (and use up) the newest code for a phone. Five wrong tries end it.
pub async fn otp_verify(db: &Db, phone: &str, code: &str) -> Result<String> {
    let phone = super::patients::normalize_phone(phone);
    let now = now_ms();
    let last: Option<(String, String, i64)> = sqlx::query_as(&db.sql(
        "SELECT id, code_hash, attempts FROM public_booking_otps WHERE phone = ? AND used_at IS NULL AND expires_at > ? ORDER BY created_at DESC LIMIT 1",
    ))
    .bind(&phone)
    .bind(now)
    .fetch_optional(db.pool())
    .await?;
    let (id, hash, attempts) = last.ok_or_else(|| StoreError::Invalid("The code has expired. Send a new one.".into()))?;
    if attempts >= 5 {
        return Err(StoreError::Invalid("Too many wrong codes. Send a new one.".into()));
    }
    if hash != hash_code(&phone, code.trim()) {
        sqlx::query(&db.sql("UPDATE public_booking_otps SET attempts = attempts + 1 WHERE id = ?")).bind(&id).execute(db.pool()).await?;
        return Err(StoreError::Invalid("That code is not right".into()));
    }
    sqlx::query(&db.sql("UPDATE public_booking_otps SET used_at = ? WHERE id = ?")).bind(now).bind(&id).execute(db.pool()).await?;
    Ok(phone)
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OnlineBook {
    #[serde(alias = "doctor_id")]
    pub practitioner_id: String,
    pub clinic_id: String,
    pub date: String,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    /// One of the patients on the phone…
    #[serde(default)]
    pub patient_id: Option<String>,
    /// …or someone new on this phone.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub age: Option<i64>,
    #[serde(default)]
    pub gender: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// How an online booking is made, besides who and when.
pub struct How<'a> {
    /// public_web | whatsapp
    pub source: &'a str,
    /// The WhatsApp chat it is made in: that chat gets the news, not a template.
    pub conversation: Option<&'a str>,
    pub answers: Vec<Answer>,
    /// What to pay with the booking.
    pub quote: Option<super::booking_steps::Quote>,
}

/// Book online for a phone that passed its code.
pub async fn book_online(db: &Db, phone: &str, o: &OnlineBook) -> Result<Appointment> {
    book_online_as(db, phone, o, How { source: "public_web", conversation: None, answers: vec![], quote: None }).await
}

/// One of the patients on this phone, or someone new.
async fn online_patient(tx: &mut Tx, mine: &[super::patients::Patient], phone: &str, o: &OnlineBook) -> Result<String> {
    match clean(&o.patient_id) {
        Some(p) if mine.iter().any(|x| x.id == p) => Ok(p),
        Some(_) => Err(StoreError::Invalid("Choose who the appointment is for".into())),
        None => {
            let name = clean(&o.name).ok_or_else(|| StoreError::Invalid("Enter the patient's name".into()))?;
            let np = super::patients::NewPatient { name, phone: Some(phone.to_owned()), age: o.age, gender: clean(&o.gender), ..Default::default() };
            Ok(super::patients::create(tx, &np, Some(&o.clinic_id), None).await?.id)
        }
    }
}

pub(crate) async fn book_online_as(db: &Db, phone: &str, o: &OnlineBook, how: How<'_>) -> Result<Appointment> {
    if let Some(k) = clean(&o.idempotency_key) {
        let q = db.sql("SELECT id FROM appointments WHERE idempotency_key = ? AND deleted_at IS NULL");
        if let Some(id) = sqlx::query_scalar::<_, String>(&q).bind(&k).fetch_optional(db.pool()).await? {
            return get(db, &id).await;
        }
    }
    let mine = super::patients::by_phone(db, phone).await?;
    let mut tx = db.begin().await?;
    let patient_id = online_patient(&mut tx, &mine, phone, o).await?;
    let b = BookInput {
        patient_id,
        practitioner_id: o.practitioner_id.clone(),
        clinic_id: o.clinic_id.clone(),
        date: o.date.clone(),
        time: o.time.clone(),
        session: o.session.clone(),
        idempotency_key: o.idempotency_key.clone(),
        hold_minutes: how.quote.as_ref().filter(|q| q.required).map(|q| q.hold_minutes),
        answers: how.answers,
        ..Default::default()
    };
    let id = book_in(db, &mut tx, &b, how.source, None, None, true).await?;
    let mut a = get_tx(&mut tx, &id).await?;
    if let Some(q) = &how.quote {
        super::booking_steps::bill(&mut tx, &a, q, how.conversation).await?;
        a = get_tx(&mut tx, &id).await?;
    }
    if a.status == "booked" {
        booked_online(&mut tx, &a, how.conversation.is_none()).await?;
    }
    tx.commit().await?;
    Ok(a)
}

/// It counts now: staff see it, and the patient is told unless the chat they booked in says so.
pub(crate) async fn booked_online(tx: &mut Tx, a: &Appointment, tell: bool) -> Result<()> {
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::Receptionist),
            clinic_id: Some(&a.clinic_id),
            kind: "booking.online",
            title: format!("Booked online: {}", a.patient_name),
            body: format!("{} with {}", a.token.clone().unwrap_or_else(|| a.starts_at.replace('T', " ")), a.doctor_name),
            action_url: Some("/bookings".into()),
            urgent: false,
        },
    )
    .await?;
    if tell { tell_patient(tx, a, "appointment.booked").await } else { Ok(()) }
}

/// The patient asks for a day; staff give the time.
pub(crate) async fn ask_online(db: &Db, phone: &str, o: &OnlineBook, period: &str, how: How<'_>) -> Result<String> {
    let mine = super::patients::by_phone(db, phone).await?;
    let mut tx = db.begin().await?;
    let patient_id = online_patient(&mut tx, &mine, phone, o).await?;
    let r = RequestInput {
        clinic_id: o.clinic_id.clone(),
        practitioner_id: o.practitioner_id.clone(),
        patient_id,
        preferred_date: o.date.clone(),
        period: Some(period.to_owned()),
        answers: how.answers,
    };
    let id = ask_in(&mut tx, &r, how.source).await?;
    let body = format!("{}, {period}. Give a time in Bookings.", super::patient_messages::when(&o.date));
    notifications::notify_clinic(&mut tx, &[Role::Receptionist], &o.clinic_id, None, "booking.request", "A patient asks for a visit", &body, "/bookings")
        .await?;
    tx.commit().await?;
    Ok(id)
}

/// "24 Dec 2026, 10:30 with Dr. Anu Mathew", or the token for a token booking.
pub(crate) fn detail(a: &Appointment) -> String {
    match &a.token {
        Some(t) => format!("token {t} on {} with {}", super::patient_messages::when(a.starts_at.get(..10).unwrap_or(&a.starts_at)), a.doctor_name),
        None => format!("{} with {}", super::patient_messages::when(&a.starts_at), a.doctor_name),
    }
}

/// Tell the patient about their booking (WhatsApp template; see patient_messages).
pub(crate) async fn tell_patient(tx: &mut Tx, a: &Appointment, event: &str) -> Result<()> {
    super::patient_messages::tell(
        tx,
        super::patient_messages::Tell { event, patient_id: &a.patient_id, clinic_id: Some(&a.clinic_id), detail: detail(a), key: a.id.clone() },
    )
    .await
}

/// The patient cancels their own online booking (phone checked by the caller).
pub async fn cancel_online(db: &Db, phone: &str, id: &str) -> Result<Appointment> {
    let a = get(db, id).await?;
    if a.phone.as_deref() != Some(phone) {
        return Err(StoreError::NotFound);
    }
    cancel(db, id, "Patient cancelled online", None).await
}

/// Today's bookings at a clinic for the patients on a phone (kiosk check-in), not yet checked in.
pub async fn today_for_phone(db: &Db, phone: &str, clinic_id: &str) -> Result<Vec<Appointment>> {
    let ids: Vec<String> = super::patients::by_phone(db, phone).await?.into_iter().map(|p| p.id).collect();
    let mut out = Vec::new();
    for pid in ids {
        let rows: Vec<Appointment> = sqlx::query_as(&db.sql(&format!(
            "{ROW} WHERE a.patient_id = ? AND a.clinic_id = ? AND a.starts_at >= ? AND a.starts_at <= ? AND a.status IN ('booked', 'confirmed') AND a.deleted_at IS NULL ORDER BY a.starts_at"
        )))
        .bind(&pid)
        .bind(clinic_id)
        .bind(format!("{}T00:00", today()))
        .bind(format!("{}T23:59", today()))
        .fetch_all(db.pool())
        .await?;
        out.extend(rows.into_iter().map(finish));
    }
    out.sort_by(|a, b| a.starts_at.cmp(&b.starts_at));
    Ok(out)
}
