//! Check-in, tokens, today's list, and the doctor finishing a visit (charges for reception, a prescription for the
//! pharmacy, notifications to both).

use super::notifications::{self, New};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::numbering;
use clinicflow_domain::visit::{VisitStatus, step};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Doctor {
    pub id: String,
    pub name: String,
    pub speciality: String,
    pub token_letter: String,
}

pub async fn doctors(db: &Db) -> Result<Vec<Doctor>> {
    Ok(sqlx::query_as("SELECT id, name, speciality, token_letter FROM doctors WHERE active = 1 AND deleted_at IS NULL ORDER BY name")
        .fetch_all(db.pool())
        .await?)
}

#[derive(Debug, Clone, Deserialize)]
pub struct CheckIn {
    pub patient_id: String,
    pub doctor_id: String,
    #[serde(default)]
    pub reason: String,
    /// Booked visits that must be paid before check-in wait at the billing counter first.
    #[serde(default)]
    pub pay_first: bool,
    /// Services to bill for this visit now (usually the consultation).
    #[serde(default)]
    pub charges: Vec<ChargeIn>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChargeIn {
    pub service_id: String,
    #[serde(default = "one")]
    pub qty: i64,
}

fn one() -> i64 {
    1
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct VisitRow {
    pub id: String,
    pub token: String,
    pub status: String,
    pub reason: String,
    pub visit_date: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub age: Option<i64>,
    pub flags: String,
    pub doctor_id: String,
    pub doctor_name: String,
    pub checked_in_at: i64,
}

const ROW: &str = "SELECT v.id, v.token, v.status, v.reason, v.visit_date, p.id AS patient_id, p.name AS patient_name, p.mrn, p.age, p.flags, d.id AS doctor_id, d.name AS doctor_name, v.checked_in_at FROM visits v JOIN patients p ON p.id = v.patient_id JOIN doctors d ON d.id = v.doctor_id";

pub async fn check_in(tx: &mut Tx, c: &CheckIn) -> Result<VisitRow> {
    let letter: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT token_letter FROM doctors WHERE id = ? AND active = 1")).bind(&c.doctor_id).fetch_optional(&mut *tx.tx).await?;
    let letter = letter.ok_or_else(|| StoreError::Invalid("Choose a doctor".into()))?;
    let clinic: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM doctors WHERE id = ?")).bind(&c.doctor_id).fetch_optional(&mut *tx.tx).await?;
    let day = today();
    let n = tx.next_number(&format!("token:{}:{day}", c.doctor_id)).await?;
    let token = numbering::token(letter.chars().next().unwrap_or('A'), n);
    let id = clinicflow_domain::new_id();
    let status = if c.pay_first { VisitStatus::AwaitingPayment } else { VisitStatus::Waiting };
    let q = tx.sql("INSERT INTO visits (id, patient_id, doctor_id, clinic_id, visit_date, token, reason, status, pay_first, checked_in_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(&c.patient_id)
        .bind(&c.doctor_id)
        .bind(clinic.unwrap_or_default())
        .bind(&day)
        .bind(&token)
        .bind(c.reason.trim())
        .bind(status.as_str())
        .bind(super::flag(c.pay_first))
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("visits", &id, "insert", &json!({"patient_id": c.patient_id, "doctor_id": c.doctor_id, "token": token, "status": status.as_str()})).await?;
    add_charges(tx, &id, Some(&c.doctor_id), &c.charges).await?;
    if c.pay_first {
        notifications::notify(
            tx,
            New {
                user_id: None,
                role: Some("reception"),
                kind: "billing.ready",
                title: format!("Pay before check-in: token {token}"),
                body: "Booked visit waiting to pay.".into(),
                link: Some("/billing".into()),
                urgent: false,
            },
        )
        .await?;
    }
    let q = tx.sql(&format!("{ROW} WHERE v.id = ?"));
    Ok(sqlx::query_as(&q).bind(&id).fetch_one(&mut *tx.tx).await?)
}

async fn add_charges(tx: &mut Tx, visit_id: &str, doctor_id: Option<&str>, charges: &[ChargeIn]) -> Result<()> {
    for ch in charges {
        if ch.qty < 1 {
            return Err(StoreError::Invalid("Quantity must be at least 1".into()));
        }
        let share: Option<i64> = sqlx::query_scalar(&tx.sql("SELECT doctor_share FROM services WHERE id = ? AND active = 1"))
            .bind(&ch.service_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
        let share = share.ok_or_else(|| StoreError::Invalid("Unknown service".into()))?;
        let id = clinicflow_domain::new_id();
        let q = tx.sql(
            "INSERT INTO visit_charges (id, visit_id, service_id, doctor_id, qty, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 1, ?, ?)",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q)
            .bind(&id)
            .bind(visit_id)
            .bind(&ch.service_id)
            .bind(if share == 1 { doctor_id } else { None })
            .bind(ch.qty)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("visit_charges", &id, "insert", &json!({"visit_id": visit_id, "service_id": ch.service_id, "qty": ch.qty})).await?;
    }
    Ok(())
}

pub async fn today_list(db: &Db, doctor_id: Option<&str>) -> Result<Vec<VisitRow>> {
    let day = today();
    let q = format!(
        "{ROW} WHERE v.visit_date = ? AND v.deleted_at IS NULL{} ORDER BY v.checked_in_at",
        if doctor_id.is_some() { " AND v.doctor_id = ?" } else { "" }
    );
    let sql = db.sql(&q);
    let mut query = sqlx::query_as(&sql).bind(day);
    if let Some(d) = doctor_id {
        query = query.bind(d.to_owned());
    }
    Ok(query.fetch_all(db.pool()).await?)
}

pub async fn get(db: &Db, id: &str) -> Result<VisitRow> {
    sqlx::query_as(&db.sql(&format!("{ROW} WHERE v.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

pub async fn set_status(tx: &mut Tx, visit_id: &str, to: VisitStatus) -> Result<()> {
    let cur: Option<String> = sqlx::query_scalar(&tx.sql("SELECT status FROM visits WHERE id = ?")).bind(visit_id).fetch_optional(&mut *tx.tx).await?;
    let from = cur.as_deref().and_then(VisitStatus::parse).ok_or(StoreError::NotFound)?;
    step(from, to).map_err(|e| StoreError::Conflict(e.to_string()))?;
    let q = tx.sql("UPDATE visits SET status = ?, finished_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
    let finished = (to == VisitStatus::Finished).then(now_ms);
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q).bind(to.as_str()).bind(finished).bind(hlc).bind(dev).bind(visit_id).execute(&mut *tx.tx).await?;
    tx.log("visits", visit_id, "update", &json!({"status": to.as_str()})).await?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct Finish {
    #[serde(default)]
    pub charges: Vec<ChargeIn>,
    #[serde(default)]
    pub medicines: Vec<MedicineIn>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MedicineIn {
    /// From the medicine list; `None` when the doctor typed one that is not in it ("Written as typed").
    pub medicine_id: Option<String>,
    pub written_as: String,
    #[serde(default)]
    pub morning: i64,
    #[serde(default)]
    pub noon: i64,
    #[serde(default)]
    pub night: i64,
    #[serde(default)]
    pub days: i64,
    #[serde(default)]
    pub instructions: String,
}

/// The doctor taps Finish: charges go to reception's "Ready to bill", medicines to the pharmacy's prescriptions.
pub async fn finish(tx: &mut Tx, visit_id: &str, f: &Finish) -> Result<()> {
    let row: Option<(String, String, String, String)> =
        sqlx::query_as(&tx.sql("SELECT v.status, v.patient_id, v.doctor_id, v.token FROM visits v WHERE v.id = ?"))
            .bind(visit_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
    let (status, patient_id, doctor_id, token) = row.ok_or(StoreError::NotFound)?;
    if status == VisitStatus::Waiting.as_str() || status == VisitStatus::WithNurse.as_str() {
        set_status(tx, visit_id, VisitStatus::WithDoctor).await?;
    }
    set_status(tx, visit_id, VisitStatus::Finished).await?;
    add_charges(tx, visit_id, Some(&doctor_id), &f.charges).await?;
    let name: String = sqlx::query_scalar(&tx.sql("SELECT name FROM patients WHERE id = ?")).bind(&patient_id).fetch_one(&mut *tx.tx).await?;
    if !f.medicines.is_empty() {
        let rx = clinicflow_domain::new_id();
        let q = tx.sql("INSERT INTO prescriptions (id, visit_id, patient_id, doctor_id, status, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 'waiting', ?, 1, ?, ?)");
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(&rx).bind(visit_id).bind(&patient_id).bind(&doctor_id).bind(now_ms()).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
        tx.log("prescriptions", &rx, "insert", &json!({"visit_id": visit_id})).await?;
        for m in &f.medicines {
            if m.written_as.trim().is_empty() {
                return Err(StoreError::Invalid("A medicine has no name".into()));
            }
            let id = clinicflow_domain::new_id();
            let q = tx.sql("INSERT INTO prescription_items (id, prescription_id, medicine_id, written_as, dose_morning, dose_noon, dose_night, days, instructions, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)");
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q)
                .bind(&id)
                .bind(&rx)
                .bind(&m.medicine_id)
                .bind(m.written_as.trim())
                .bind(m.morning)
                .bind(m.noon)
                .bind(m.night)
                .bind(m.days)
                .bind(&m.instructions)
                .bind(hlc)
                .bind(dev)
                .execute(&mut *tx.tx)
                .await?;
            tx.log("prescription_items", &id, "insert", &serde_json::to_value(m).unwrap_or_default()).await?;
        }
        notifications::notify(
            tx,
            New {
                user_id: None,
                role: Some("pharmacist"),
                kind: "pharmacy.prescription",
                title: format!("New prescription: {name}, {token}"),
                body: format!("{} medicines", f.medicines.len()),
                link: Some("/pharmacy".into()),
                urgent: false,
            },
        )
        .await?;
    }
    notifications::notify(
        tx,
        New {
            user_id: None,
            role: Some("reception"),
            kind: "billing.ready",
            title: format!("Ready to bill: {name}, {token}"),
            body: "Doctor finished.".into(),
            link: Some("/billing".into()),
            urgent: false,
        },
    )
    .await?;
    Ok(())
}

/// Active clinics (a single-clinic tenant maps its WhatsApp number to the clinic automatically).
pub async fn clinic_ids(db: &Db) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT id FROM clinics WHERE status = 'active' AND deleted_at IS NULL").fetch_all(db.pool()).await?)
}
