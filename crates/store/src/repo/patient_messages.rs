//! Messages to patients (today's notification engine, spec §113–123 and §147; mock-up patient-messages.html, port
//! step 8a). Modules call [`tell`] inside the transaction that caused the event: the message is recorded (one per
//! event and subject, so a retried event never sends twice) and the WhatsApp worker sends the approved template
//! mapped to the event. Wording stays general ("Your lab report is ready"), never test names or results.
//! Each event can be switched off in Settings › Patient messages.

use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms, outbox};
use clinicflow_domain::new_id;
use serde::Serialize;
use serde_json::json;

/// Events a clinic can switch on or off, in the order Settings shows them: (event, what the patient is told, group).
pub const EVENTS: &[(&str, &str, &str)] = &[
    ("appointment.booked", "Booking made", "Bookings"),
    ("appointment.confirmed", "Booking confirmed", "Bookings"),
    ("appointment.rescheduled", "Booking moved to a new time", "Bookings"),
    ("appointment.cancelled", "Booking cancelled", "Bookings"),
    ("appointment.reminder", "Reminder a day and 2 hours before", "Bookings"),
    ("followup.reminder", "Follow-up visit due in 2 days", "Bookings"),
    ("encounter.arrived", "Token given at check-in", "Queue"),
    ("queue.approaching", "Turn is near (3 and 1 ahead)", "Queue"),
    ("queue.token_called", "It is your turn", "Queue"),
    ("consultation.finalized", "Visit summary ready", "Reports"),
    ("visit.feedback_request", "Asked to rate the visit, 2 hours after", "After the visit"),
    ("prescription.sent", "Prescription as a PDF, when staff press Send", "Reports"),
    ("lab.report_released", "Lab report ready", "Reports"),
    ("radiology.report_released", "Scan report ready", "Reports"),
    ("payment.received", "Payment received", "Bills"),
    ("payment.refunded", "Refund given", "Bills"),
    ("billing.dues_reminder", "Reminder of an unpaid bill, when staff press Remind", "Bills"),
];

const OFF: &str = "patient_messages.off";

/// Waiting patients told when this many are ahead of them.
pub const APPROACHING: [usize; 2] = [3, 1];

async fn off_list(v: Option<String>) -> Vec<String> {
    v.and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok()).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct Switch {
    pub event: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub on: bool,
}

pub async fn switches(db: &Db) -> Result<Vec<Switch>> {
    let v: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL")).bind(OFF).fetch_optional(db.pool()).await?;
    let off = off_list(v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v))).await;
    Ok(EVENTS.iter().map(|(event, label, group)| Switch { event, label, group, on: !off.iter().any(|o| o == event) }).collect())
}

pub(crate) async fn is_on(tx: &mut Tx, event: &str) -> Result<bool> {
    Ok(!off_list(tx.setting(OFF).await?).await.iter().any(|e| e == event))
}

pub async fn set_switch(tx: &mut Tx, event: &str, on: bool) -> Result<()> {
    if !EVENTS.iter().any(|e| e.0 == event) {
        return Err(StoreError::Invalid("Unknown message".into()));
    }
    let mut off = off_list(tx.setting(OFF).await?).await;
    off.retain(|e| e != event);
    if !on {
        off.push(event.to_owned());
    }
    tx.set_setting(OFF, &serde_json::to_string(&off).unwrap_or_else(|_| "[]".into())).await
}

/// What happened, for one patient.
pub struct Tell<'a> {
    pub event: &'a str,
    pub patient_id: &'a str,
    pub clinic_id: Option<&'a str>,
    /// Second template variable: "24 Dec 2026, 10:30 with Dr. Anu Mathew", "token M3", "PMN/INV/2612/00008".
    pub detail: String,
    /// Makes the message once-only: the booking, token or report it is about.
    pub key: String,
}

/// Record a message to the patient and queue it for WhatsApp. Never fails the work that caused it for want of a
/// phone or a switched-off event: those are recorded as skipped.
pub async fn tell(tx: &mut Tx, t: Tell<'_>) -> Result<()> {
    let dedupe = format!("{}:{}", t.event, t.key);
    let seen: i64 =
        sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM patient_messages WHERE dedupe_key = ?")).bind(&dedupe).fetch_one(&mut *tx.tx).await?;
    if seen > 0 {
        return Ok(());
    }
    let row: Option<(String, Option<String>)> = sqlx::query_as(&tx.sql("SELECT full_name, phone_e164 FROM patients WHERE id = ? AND deleted_at IS NULL"))
        .bind(t.patient_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let Some((name, phone)) = row else { return Ok(()) };
    let clinic: Option<String> = match t.clinic_id {
        Some(c) => sqlx::query_scalar(&tx.sql("SELECT name FROM clinics WHERE id = ?")).bind(c).fetch_optional(&mut *tx.tx).await?,
        None => None,
    };
    let off = off_list(tx.setting(OFF).await?).await;
    let phone = phone.map(|p| p.trim_start_matches('+').to_owned()).filter(|p| p.len() >= 8);
    let skip = if off.iter().any(|e| e == t.event) {
        Some("Switched off in Settings")
    } else if phone.is_none() {
        Some("No phone number")
    } else {
        None
    };
    let id = new_id();
    insert(
        tx,
        "patient_messages",
        &id,
        &[
            ("event", V::T(Some(t.event))),
            ("patient_id", V::T(Some(t.patient_id))),
            ("clinic_id", V::T(t.clinic_id)),
            ("channel", V::T(Some("whatsapp"))),
            ("to_phone", V::T(phone.as_deref())),
            ("detail", V::T(Some(&t.detail))),
            ("dedupe_key", V::T(Some(&dedupe))),
            ("status", V::T(Some(if skip.is_some() { "skipped" } else { "queued" }))),
            ("error", V::T(skip)),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    if let (None, Some(to)) = (skip, phone) {
        let first = name.split_whitespace().next().unwrap_or("there").to_owned();
        outbox::enqueue(
            tx,
            "whatsapp.template",
            &format!("pm:{dedupe}"),
            &json!({"to": to, "event": t.event, "vars": [first, t.detail, clinic.unwrap_or_else(|| "the clinic".into())], "message_id": id, "key": t.key}),
        )
        .await?;
    }
    Ok(())
}

/// What a notification on the phone says: a title and one line. Like the templates, never test names or results,
/// since it shows on a locked phone.
pub fn push_text(event: &str, first_name: &str, detail: &str, clinic: &str) -> (String, String) {
    let title = match event {
        "appointment.booked" => "Your booking is made",
        "appointment.confirmed" => "Your booking is confirmed",
        "appointment.rescheduled" => "Your booking has moved",
        "appointment.cancelled" => "Your booking is cancelled",
        "appointment.reminder" => "Your visit is coming up",
        "followup.reminder" => "Your follow-up visit is due",
        "encounter.arrived" => "You have a token",
        "queue.approaching" => "Your turn is near",
        "queue.token_called" => "It is your turn",
        "consultation.finalized" => "Your visit summary is ready",
        "lab.report_released" => "Your lab report is ready",
        "radiology.report_released" => "Your scan report is ready",
        "payment.received" => "We received your payment",
        "payment.refunded" => "Your refund is given",
        "billing.dues_reminder" => "An amount is still to be paid",
        "visit.feedback_request" => "How was your visit?",
        _ => "Message from the clinic",
    };
    (title.into(), format!("{first_name}: {detail}, {clinic}"))
}

/// Told on the patient's own phone by a notification instead of WhatsApp.
pub async fn mark_push(db: &Db, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    let cols = [("status", V::T(Some("sent"))), ("channel", V::T(Some("push"))), ("error", V::T(None)), ("sent_at", V::N(Some(now_ms())))];
    update(&mut tx, "patient_messages", id, &cols).await?;
    tx.commit().await
}

/// The WhatsApp worker reports back: sent, failed (with Meta's reason) or skipped (no number connected).
pub async fn mark(db: &Db, id: &str, status: &str, error: Option<&str>) -> Result<()> {
    let mut tx = db.begin().await?;
    let sent = (status == "sent").then(now_ms);
    update(&mut tx, "patient_messages", id, &[("status", V::T(Some(status))), ("error", V::T(error)), ("sent_at", V::N(sent))]).await?;
    tx.commit().await
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Sent {
    pub id: String,
    pub event: String,
    pub patient_id: String,
    pub patient_name: Option<String>,
    pub mrn: Option<String>,
    pub channel: String,
    pub to_phone: Option<String>,
    pub detail: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: i64,
    pub sent_at: Option<i64>,
}

/// The latest messages (all, or one patient's).
pub async fn log(db: &Db, patient_id: Option<&str>, limit: i64) -> Result<Vec<Sent>> {
    let mut sql = String::from(
        "SELECT m.id, m.event, m.patient_id, p.full_name AS patient_name, p.mrn, m.channel, m.to_phone, m.detail, m.status, m.error, m.created_at, m.sent_at \
         FROM patient_messages m LEFT JOIN patients p ON p.id = m.patient_id WHERE m.deleted_at IS NULL",
    );
    if patient_id.is_some() {
        sql.push_str(" AND m.patient_id = ?");
    }
    sql.push_str(" ORDER BY m.created_at DESC LIMIT ?");
    let sql = db.sql(&sql);
    let mut q = sqlx::query_as(&sql);
    if let Some(p) = patient_id {
        q = q.bind(p);
    }
    Ok(q.bind(limit).fetch_all(db.pool()).await?)
}

/// "24 Dec 2026, 10:30" from `2026-12-24T10:30`.
pub fn when(starts_at: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m: usize = starts_at.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let day = starts_at.get(8..10).map(|d| d.trim_start_matches('0')).unwrap_or("");
    let time = starts_at.get(11..16).unwrap_or("");
    let date = format!("{day} {} {}", M[m.clamp(1, 12) - 1], starts_at.get(..4).unwrap_or(""));
    if time.is_empty() || time == "00:00" { date } else { format!("{date}, {time}") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_read_plainly() {
        assert_eq!(super::when("2026-12-04T10:30"), "4 Dec 2026, 10:30");
        assert_eq!(super::when("2027-01-15"), "15 Jan 2027");
    }
}
