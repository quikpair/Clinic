//! Days a clinic is closed (mock-up docs/mockups/clinic-closures.html, port step 3b): no new bookings then, and the
//! bookings already made are cancelled with a message to the patient, or left for staff to move. No scan times either;
//! scans already booked stay (the scan is still needed) and the scan desk is told to move them.

use super::bookings::{self, Appointment, now_local};
use super::lab::{V, insert, update};
use super::reminders::local;
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::{lab::days_between, new_id, roles::Role};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Closure {
    pub id: String,
    pub starts_at: String,
    pub ends_at: String,
    pub reason: String,
    pub cancelled_count: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ClosureInput {
    pub from_date: String,
    /// Empty = the same day.
    #[serde(default)]
    pub to_date: String,
    /// Both empty = whole days. Only for a closure on one day.
    #[serde(default)]
    pub from_time: String,
    #[serde(default)]
    pub to_time: String,
    #[serde(default)]
    pub reason: String,
    /// Cancel the bookings in the period and tell the patients.
    #[serde(default)]
    pub cancel: bool,
}

fn is_time(t: &str) -> bool {
    t.len() == 5 && t.is_ascii() && t.as_bytes()[2] == b':' && t[..2].parse::<u8>().is_ok_and(|h| h < 24) && t[3..].parse::<u8>().is_ok_and(|m| m < 60)
}

fn period(c: &ClosureInput) -> Result<(String, String)> {
    let bad = |m: &str| StoreError::Invalid(m.into());
    let from = c.from_date.trim();
    let to = Some(c.to_date.trim()).filter(|t| !t.is_empty()).unwrap_or(from);
    let days = days_between(from, to).filter(|_| from.len() == 10 && to.len() == 10).ok_or_else(|| bad("Choose the dates"))?;
    if days < 0 {
        return Err(bad("Dates: From on or before To"));
    }
    if days > 366 {
        return Err(bad("A closure is at most a year. To close the clinic for good, untick Open."));
    }
    if to < today().as_str() {
        return Err(bad("These dates are over"));
    }
    let (a, b) = (c.from_time.trim(), c.to_time.trim());
    if a.is_empty() && b.is_empty() {
        return Ok((format!("{from}T00:00"), format!("{to}T23:59")));
    }
    if days > 0 {
        return Err(bad("Times are for a closure on one day"));
    }
    if !is_time(a) || !is_time(b) || a >= b {
        return Err(bad("Times: From before To"));
    }
    Ok((format!("{from}T{a}"), format!("{from}T{b}")))
}

/// Closures that are not over yet.
pub async fn list(db: &Db, clinic_id: &str) -> Result<Vec<Closure>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT id, starts_at, ends_at, reason, cancelled_count FROM clinic_closures WHERE clinic_id = ? AND ends_at >= ? AND deleted_at IS NULL ORDER BY starts_at",
    ))
    .bind(clinic_id)
    .bind(format!("{}T00:00", today()))
    .fetch_all(db.pool())
    .await?)
}

/// Closures that touch a day: start, end and reason.
pub async fn on_day(db: &Db, clinic_id: &str, date: &str) -> Result<Vec<Closure>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT id, starts_at, ends_at, reason, cancelled_count FROM clinic_closures WHERE clinic_id = ? AND starts_at <= ? AND ends_at >= ? AND deleted_at IS NULL ORDER BY starts_at",
    ))
    .bind(clinic_id)
    .bind(format!("{date}T23:59"))
    .bind(format!("{date}T00:00"))
    .fetch_all(db.pool())
    .await?)
}

/// Is the clinic closed at this time?
pub(crate) async fn covers(tx: &mut Tx, clinic_id: &str, at: &str) -> Result<bool> {
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM clinic_closures WHERE clinic_id = ? AND starts_at <= ? AND ends_at > ? AND deleted_at IS NULL");
    let n: i64 = sqlx::query_scalar(&q).bind(clinic_id).bind(at).bind(at).fetch_one(&mut *tx.tx).await?;
    Ok(n > 0)
}

/// Why the clinic is closed between two moments (ms), if it is.
pub(crate) async fn reason_between(tx: &mut Tx, clinic_id: &str, from: i64, to: i64) -> Result<Option<String>> {
    let q =
        tx.sql("SELECT reason FROM clinic_closures WHERE clinic_id = ? AND starts_at < ? AND ends_at > ? AND deleted_at IS NULL ORDER BY starts_at LIMIT 1");
    Ok(sqlx::query_scalar(&q).bind(clinic_id).bind(local(to)).bind(local(from)).fetch_optional(&mut *tx.tx).await?)
}

/// A booked scan that a closure meets.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ScanMet {
    pub id: String,
    pub starts_at: i64,
    pub scan: String,
    pub patient_name: String,
    pub phone: Option<String>,
}

/// Scans booked in the clinic's rooms in the period, still to come.
async fn scans_met(tx: &mut Tx, clinic_id: &str, from: &str, to: &str) -> Result<Vec<ScanMet>> {
    let ms = |t: &str| crate::db::day_ms(&t[..10]) + (t[11..13].parse::<i64>().unwrap_or(0) * 60 + t[14..].parse::<i64>().unwrap_or(0)) * 60_000;
    let q = tx.sql(
        "SELECT e.id, e.starts_at, s.name AS scan, p.full_name AS patient_name, p.phone FROM scan_exams e JOIN scan_rooms r ON r.id = e.room_id \
         JOIN scan_orders o ON o.id = e.scan_order_id JOIN patients p ON p.id = o.patient_id JOIN radiology_services s ON s.id = e.radiology_service_id \
         WHERE r.clinic_id = ? AND e.status = 'booked' AND e.starts_at < ? AND e.starts_at + e.duration_minutes * 60000 > ? AND e.starts_at >= ? \
         AND e.deleted_at IS NULL ORDER BY e.starts_at",
    );
    Ok(sqlx::query_as(&q).bind(clinic_id).bind(ms(to)).bind(ms(from)).bind(now_ms()).fetch_all(&mut *tx.tx).await?)
}

pub async fn preview_scans(db: &Db, clinic_id: &str, c: &ClosureInput) -> Result<Vec<ScanMet>> {
    let (from, to) = period(c)?;
    let mut tx = db.begin().await?;
    scans_met(&mut tx, clinic_id, &from, &to).await
}

/// The bookings a closure would meet: still to come, and the patient has not reached.
pub async fn preview(db: &Db, clinic_id: &str, c: &ClosureInput) -> Result<Vec<Appointment>> {
    let (from, to) = period(c)?;
    let mut tx = db.begin().await?;
    bookings::to_come(&mut tx, clinic_id, &from, &to, &now()).await
}

fn now() -> String {
    let (d, t) = now_local();
    format!("{d}T{t}")
}

pub async fn add(db: &Db, clinic_id: &str, c: &ClosureInput, user: &str) -> Result<Closure> {
    let (from, to) = period(c)?;
    let reason = c.reason.trim();
    if reason.is_empty() || reason.chars().count() > 120 {
        return Err(StoreError::Invalid("Write the reason patients will see (up to 120 letters)".into()));
    }
    let mut tx = db.begin().await?;
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM clinic_closures WHERE clinic_id = ? AND starts_at < ? AND ends_at > ? AND deleted_at IS NULL");
    let same: i64 = sqlx::query_scalar(&q).bind(clinic_id).bind(&to).bind(&from).fetch_one(&mut *tx.tx).await?;
    if same > 0 {
        return Err(StoreError::Conflict("The clinic is already closed for some of this time. Remove that closure first.".into()));
    }
    let meets = if c.cancel { bookings::to_come(&mut tx, clinic_id, &from, &to, &now()).await? } else { vec![] };
    let id = new_id();
    insert(
        &mut tx,
        "clinic_closures",
        &id,
        &[
            ("clinic_id", V::T(Some(clinic_id))),
            ("starts_at", V::T(Some(&from))),
            ("ends_at", V::T(Some(&to))),
            ("reason", V::T(Some(reason))),
            ("cancelled_count", V::N(Some(meets.len() as i64))),
            ("created_by", V::T(Some(user))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    for a in &meets {
        bookings::cancel_told(&mut tx, a, &format!("Clinic closed: {reason}"), user).await?;
    }
    let scans = scans_met(&mut tx, clinic_id, &from, &to).await?.len();
    if scans > 0 {
        let title =
            if scans == 1 { "1 scan is booked while the clinic is closed".to_owned() } else { format!("{scans} scans are booked while the clinic is closed") };
        let body = format!("Closed: {reason}. Call the patients and move them to another time.");
        super::notifications::notify_clinic(&mut tx, &[Role::RadiologyTechnician], clinic_id, None, "radiology.move_scans", &title, &body, "/scans").await?;
    }
    tx.commit().await?;
    Ok(Closure { id, starts_at: from, ends_at: to, reason: reason.into(), cancelled_count: meets.len() as i64 })
}

/// Open again. Bookings that were cancelled stay cancelled.
pub async fn remove(db: &Db, clinic_id: &str, id: &str) -> Result<()> {
    if !list(db, clinic_id).await?.iter().any(|c| c.id == id) {
        return Err(StoreError::NotFound);
    }
    let mut tx = db.begin().await?;
    update(&mut tx, "clinic_closures", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await?;
    Ok(())
}
