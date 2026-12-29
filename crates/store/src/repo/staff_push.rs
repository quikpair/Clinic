//! Staff notifications on their own phone or computer (mock-up docs/mockups/my-notifications.html). The bell shows
//! everything; each person chooses what also reaches their devices. A device is told only the kind of thing that
//! happened, never a patient's name, because a locked screen can be read by anyone.

use super::portal::Phone;
use crate::{Db, Result, StoreError, Tx, now_ms, outbox};
use clinicflow_domain::roles::Role::{self, *};
use serde::Serialize;
use serde_json::json;

pub const JOB: &str = "push.staff";

/// A notification that arrives here later than this (a clinic PC was offline) is only in the bell.
const FRESH_MS: i64 = 15 * 60_000;

struct Group {
    key: &'static str,
    label: &'static str,
    /// Starts of the event keys in it.
    kinds: &'static [&'static str],
    /// Who gets these; administrators see every group.
    roles: &'static [Role],
}

const GROUPS: [Group; 9] = [
    Group { key: "visits", label: "Patients waiting and referred to me", kinds: &["queue.", "encounter.", "referral."], roles: &[Doctor, Nurse] },
    Group {
        key: "bookings",
        label: "Bookings and time off",
        kinds: &["booking.", "appointment.", "time_off."],
        roles: &[Receptionist, BookingOperator, Doctor, BillingStaff, Accountant],
    },
    Group {
        key: "money",
        label: "Bills, payments and refunds",
        kinds: &["billing.", "payment.", "expense."],
        roles: &[BillingStaff, Accountant, Receptionist],
    },
    Group {
        key: "pharmacy",
        label: "Prescriptions and stock",
        kinds: &["pharmacy."],
        roles: &[Pharmacist, PharmacyManager, PurchaseOfficer, InventoryManager, WarehouseManager],
    },
    Group { key: "lab", label: "Lab orders and results", kinds: &["lab."], roles: &[Doctor, LabTechnician, LabManager] },
    Group { key: "scans", label: "Scans and reports", kinds: &["radiology."], roles: &[Doctor, RadiologyTechnician, Radiologist] },
    Group { key: "whatsapp", label: "WhatsApp chats", kinds: &["whatsapp."], roles: &[Receptionist, BookingOperator] },
    Group { key: "tasks", label: "Tasks for me", kinds: &["task."], roles: &Role::ALL },
    Group { key: "attendance", label: "My attendance, leave and salary", kinds: &["attendance.", "leave.", "salary.", "staff."], roles: &Role::ALL },
];

fn group(kind: &str) -> Option<&'static str> {
    GROUPS.iter().find(|g| g.kinds.iter().any(|k| kind.starts_with(k))).map(|g| g.key)
}

/// What a device shows for one kind of event.
fn words(kind: &str) -> &'static str {
    match kind {
        "queue.checked_in" | "encounter.arrived" => "A patient is waiting",
        "referral.received" => "A patient was referred to you",
        "booking.waitlist_offer" => "A time is free for someone on the waiting list",
        "booking.online" => "New online booking",
        "booking.request" => "A patient asks for a visit",
        "booking.paid_cancelled" => "A paid booking was cancelled",
        "time_off.requested" => "Time off to approve",
        "time_off.decided" => "Your time off was answered",
        "billing.ready" => "A patient is ready to pay",
        "billing.refund_approval" => "Refund to approve",
        "expense.approve" => "Expense to approve",
        "expense.due" => "Bills to pay today",
        "payment.online" => "Online payment news",
        "pharmacy.prescription" => "New prescription",
        "pharmacy.order_approval" => "Purchase order to approve",
        "pharmacy.low_stock" => "Medicines running low",
        "pharmacy.stock_today" => "Pharmacy stock today",
        "pharmacy.transfer" => "Stock transfer news",
        "lab.order" => "New lab order",
        "lab.critical" => "Critical lab result",
        "radiology.order" => "New scan to book",
        "radiology.to_report" => "Scan ready to report",
        "radiology.report" => "Scan report ready",
        "radiology.move_scans" => "Scans to move",
        "whatsapp.message" => "New WhatsApp message",
        "whatsapp.handover" => "A WhatsApp chat needs a reply",
        "task.new" => "New task",
        "attendance.ask" => "Still at work?",
        "attendance.closed" => "You were checked out",
        "attendance.request" => "Attendance to review",
        "attendance.decided" => "Your attendance was checked",
        "leave.request" => "Leave to approve",
        "leave.decided" => "Your leave was answered",
        "staff.document" => "A staff document runs out",
        "salary.slip" => "Your salary slip is ready",
        "record.opened" => "A patient's record was opened",
        k => match group(k) {
            Some("lab") => "Lab news",
            Some("scans") => "Scan news",
            Some("bookings") => "Booking news",
            Some("money") => "Billing news",
            Some("pharmacy") => "Pharmacy news",
            _ => "New notification",
        },
    }
}

#[derive(Debug, Serialize)]
pub struct Choice {
    pub key: &'static str,
    pub label: &'static str,
    pub on: bool,
}

fn split(off: Option<String>) -> Vec<String> {
    off.unwrap_or_default().split(',').filter(|k| !k.is_empty()).map(String::from).collect()
}

/// The kinds this person can get, and which reach their devices.
pub async fn choices(db: &Db, user_id: &str, roles: &[Role]) -> Result<Vec<Choice>> {
    let off = split(sqlx::query_scalar(&db.sql("SELECT kinds_off FROM notification_choices WHERE user_id = ?")).bind(user_id).fetch_optional(db.pool()).await?);
    let boss = roles.iter().any(|r| matches!(r, CompanyAdmin | ClinicAdmin));
    Ok(GROUPS
        .iter()
        .filter(|g| boss || g.roles.iter().any(|r| roles.contains(r)))
        .map(|g| Choice { key: g.key, label: g.label, on: !off.iter().any(|o| o == g.key) })
        .collect())
}

pub async fn choose(db: &Db, user_id: &str, off: &[String]) -> Result<()> {
    if off.iter().any(|o| !GROUPS.iter().any(|g| g.key == o)) {
        return Err(StoreError::Invalid("Unknown kind of notification".into()));
    }
    let q = db.sql("INSERT INTO notification_choices (user_id, kinds_off) VALUES (?, ?) ON CONFLICT (user_id) DO UPDATE SET kinds_off = excluded.kinds_off");
    sqlx::query(&q).bind(user_id).bind(off.join(",")).execute(db.pool()).await?;
    Ok(())
}

/// Send this person's notifications to the device of this sign-in.
pub async fn turn_on(db: &Db, user_id: &str, token: &str, p: &Phone) -> Result<()> {
    // Those of ended sign-ins have no use any more.
    sqlx::query("DELETE FROM staff_push WHERE NOT EXISTS (SELECT 1 FROM sessions s WHERE s.token_hash = staff_push.token_hash)").execute(db.pool()).await?;
    let q = db.sql(
        "INSERT INTO staff_push (id, token_hash, user_id, endpoint, p256dh, auth, created_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (endpoint) DO UPDATE SET token_hash = excluded.token_hash, user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth",
    );
    sqlx::query(&q)
        .bind(clinicflow_domain::new_id())
        .bind(super::auth::token_hash(token))
        .bind(user_id)
        .bind(&p.endpoint)
        .bind(&p.p256dh)
        .bind(&p.auth)
        .bind(now_ms())
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn turn_off(db: &Db, token: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM staff_push WHERE token_hash = ?")).bind(super::auth::token_hash(token)).execute(db.pool()).await?;
    Ok(())
}

pub async fn is_on(db: &Db, token: &str) -> Result<bool> {
    let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM staff_push WHERE token_hash = ?");
    Ok(sqlx::query_scalar::<_, i64>(&q).bind(super::auth::token_hash(token)).fetch_one(db.pool()).await? > 0)
}

pub async fn gone(db: &Db, endpoint: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM staff_push WHERE endpoint = ?")).bind(endpoint).execute(db.pool()).await?;
    Ok(())
}

/// Send a notification just stored to the person's devices, when they have any and want this kind. Urgent ones
/// (a critical result) always go.
pub async fn later(tx: &mut Tx, id: &str, user_id: &str, kind: &str, urgent: bool, created_at: i64) -> Result<()> {
    if created_at < now_ms() - FRESH_MS {
        return Ok(());
    }
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM staff_push p JOIN sessions s ON s.token_hash = p.token_hash WHERE p.user_id = ? AND s.expires_at > ?");
    if sqlx::query_scalar::<_, i64>(&q).bind(user_id).bind(now_ms()).fetch_one(&mut *tx.tx).await? == 0 {
        return Ok(());
    }
    if !urgent && let Some(g) = group(kind) {
        let q = tx.sql("SELECT kinds_off FROM notification_choices WHERE user_id = ?");
        if split(sqlx::query_scalar(&q).bind(user_id).fetch_optional(&mut *tx.tx).await?).iter().any(|o| o == g) {
            return Ok(());
        }
    }
    outbox::enqueue(tx, JOB, &format!("{JOB}:{id}"), &json!({"id": id})).await
}

/// What to show and where. None: already read in the bell, or no device is left.
pub async fn message(db: &Db, id: &str) -> Result<Option<(String, Vec<Phone>)>> {
    let q = db.sql("SELECT user_id, type, priority FROM app_notifications WHERE id = ? AND read_at IS NULL AND deleted_at IS NULL");
    let Some((user, kind, priority)) = sqlx::query_as::<_, (String, String, String)>(&q).bind(id).fetch_optional(db.pool()).await? else {
        return Ok(None);
    };
    let q = db.sql(
        "SELECT p.endpoint, p.p256dh, p.auth, '/' AS link FROM staff_push p JOIN sessions s ON s.token_hash = p.token_hash WHERE p.user_id = ? AND s.expires_at > ?",
    );
    let phones: Vec<Phone> = sqlx::query_as(&q).bind(&user).bind(now_ms()).fetch_all(db.pool()).await?;
    let title = if priority == "high" { format!("Urgent: {}", words(&kind)) } else { words(&kind).to_owned() };
    Ok((!phones.is_empty()).then_some((title, phones)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_group_or_is_always_sent() {
        assert_eq!(group("lab.critical"), Some("lab"));
        assert_eq!(group("time_off.requested"), Some("bookings"));
        assert_eq!(group("record.opened"), None);
        assert_eq!(words("pharmacy.something_new"), "Pharmacy news");
        for g in GROUPS {
            assert!(g.kinds.iter().all(|k| k.ends_with('.')), "{}", g.key);
        }
    }
}
