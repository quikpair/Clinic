//! Pharmacy counter: prescriptions from doctors, medicine search with stock, and the sale (FEFO batches).

use super::billing::{self, BillOut, LineIn, PaymentIn};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::Paise;
use clinicflow_domain::billing::{Line, check_discount};
use clinicflow_domain::pharmacy::{Batch, Dose, fefo, qty_for};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Medicine {
    pub id: String,
    pub name: String,
    pub generic: String,
    pub category: String,
    pub pack_size: i64,
    pub unit: String,
    pub mrp_per_unit: i64,
    pub gst_pct: i64,
    pub schedule: String,
    pub in_stock: i64,
    /// Batch that would be sold first, and its expiry.
    pub next_batch: Option<String>,
    pub next_expiry: Option<String>,
}

const MED: &str = "SELECT m.id, m.name, m.generic, m.category, m.pack_size, m.unit, m.mrp_per_unit, m.gst_pct, m.schedule, \
    CAST(COALESCE((SELECT SUM(b.on_hand) FROM batches b WHERE b.medicine_id = m.id AND b.on_hand > 0 AND b.expiry > ?), 0) AS BIGINT) AS in_stock, \
    (SELECT b.batch_no FROM batches b WHERE b.medicine_id = m.id AND b.on_hand > 0 AND b.expiry > ? ORDER BY b.expiry LIMIT 1) AS next_batch, \
    (SELECT b.expiry FROM batches b WHERE b.medicine_id = m.id AND b.on_hand > 0 AND b.expiry > ? ORDER BY b.expiry LIMIT 1) AS next_expiry \
    FROM medicines m WHERE m.active = 1 AND m.deleted_at IS NULL";

pub async fn search(db: &Db, q: &str, limit: i64) -> Result<Vec<Medicine>> {
    let d = today();
    let like = format!("%{}%", q.trim().to_lowercase());
    Ok(sqlx::query_as(&db.sql(&format!("{MED} AND (LOWER(m.name) LIKE ? OR LOWER(m.generic) LIKE ?) ORDER BY m.name LIMIT ?")))
        .bind(&d)
        .bind(&d)
        .bind(&d)
        .bind(&like)
        .bind(&like)
        .bind(limit)
        .fetch_all(db.pool())
        .await?)
}

async fn medicine(db: &Db, id: &str) -> Result<Option<Medicine>> {
    let d = today();
    Ok(sqlx::query_as(&db.sql(&format!("{MED} AND m.id = ?"))).bind(&d).bind(&d).bind(&d).bind(id).fetch_optional(db.pool()).await?)
}

#[derive(Debug, Clone, Serialize)]
pub struct RxItem {
    pub id: String,
    pub written_as: String,
    pub dose: String,
    pub days: i64,
    pub instructions: String,
    /// Units to give: dose per day × days.
    pub qty: i64,
    /// `None` when the doctor typed a medicine that is not in the list: the pharmacist chooses what to give.
    pub medicine: Option<Medicine>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RxCard {
    pub id: String,
    pub visit_id: String,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: String,
    pub flags: String,
    pub doctor_name: String,
    pub created_at: i64,
    pub items: Vec<RxItem>,
}

#[derive(sqlx::FromRow)]
struct RxRow {
    id: String,
    visit_id: String,
    patient_id: String,
    patient_name: String,
    age: Option<i64>,
    mrn: String,
    token: String,
    flags: String,
    doctor_name: String,
    created_at: i64,
}

#[derive(sqlx::FromRow)]
struct ItemRow {
    id: String,
    medicine_id: Option<String>,
    written_as: String,
    dose_morning: i64,
    dose_noon: i64,
    dose_night: i64,
    days: i64,
    instructions: String,
}

/// Prescriptions waiting at the pharmacy, oldest first.
pub async fn waiting(db: &Db) -> Result<Vec<RxCard>> {
    let rows: Vec<RxRow> = sqlx::query_as(
        "SELECT r.id, r.visit_id, p.id AS patient_id, p.name AS patient_name, p.age, p.mrn, v.token, p.flags, d.name AS doctor_name, r.created_at \
         FROM prescriptions r JOIN patients p ON p.id = r.patient_id JOIN visits v ON v.id = r.visit_id JOIN doctors d ON d.id = r.doctor_id \
         WHERE r.status = 'waiting' AND r.deleted_at IS NULL ORDER BY r.created_at",
    )
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let items: Vec<ItemRow> = sqlx::query_as(&db.sql("SELECT id, medicine_id, written_as, dose_morning, dose_noon, dose_night, days, instructions FROM prescription_items WHERE prescription_id = ? ORDER BY id"))
            .bind(&r.id)
            .fetch_all(db.pool())
            .await?;
        let mut list = Vec::new();
        for i in items {
            let dose = Dose { morning: i.dose_morning as u8, noon: i.dose_noon as u8, night: i.dose_night as u8 };
            let medicine = match &i.medicine_id {
                Some(m) => medicine(db, m).await?,
                None => None,
            };
            list.push(RxItem {
                id: i.id,
                written_as: i.written_as,
                dose: format!("{}-{}-{}", i.dose_morning, i.dose_noon, i.dose_night),
                days: i.days,
                instructions: i.instructions,
                qty: qty_for(dose, i.days),
                medicine,
            });
        }
        out.push(RxCard {
            id: r.id,
            visit_id: r.visit_id,
            patient_id: r.patient_id,
            patient_name: r.patient_name,
            age: r.age,
            mrn: r.mrn,
            token: r.token,
            flags: r.flags,
            doctor_name: r.doctor_name,
            created_at: r.created_at,
            items: list,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaleLine {
    pub medicine_id: String,
    pub qty: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Sale {
    pub patient_id: Option<String>,
    pub prescription_id: Option<String>,
    pub lines: Vec<SaleLine>,
    #[serde(default)]
    pub discount_pct: i64,
    /// Collect now; `None` adds it to the patient's account (needs a patient).
    pub payment: Option<PaymentIn>,
}

/// Sell: pick batches first-expiry-first-out, move stock, bill at MRP (GST included), take payment.
pub async fn sell(tx: &mut Tx, s: &Sale, user_id: &str, is_admin: bool, max_discount_pct: i64) -> Result<BillOut> {
    if s.lines.is_empty() {
        return Err(StoreError::Invalid("Nothing on the bill".into()));
    }
    if s.payment.is_none() && s.patient_id.is_none() {
        return Err(StoreError::Invalid("Pick a patient to add this to their account".into()));
    }
    check_discount(s.discount_pct, max_discount_pct, is_admin).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let day = today();
    let mut lines = Vec::new();
    let mut moves = Vec::new();
    for l in &s.lines {
        let m: Option<(String, i64, i64, String)> =
            sqlx::query_as(&tx.sql("SELECT name, mrp_per_unit, gst_pct, schedule FROM medicines WHERE id = ? AND active = 1"))
                .bind(&l.medicine_id)
                .fetch_optional(&mut *tx.tx)
                .await?;
        let (name, mrp, gst, schedule) = m.ok_or_else(|| StoreError::Invalid("Unknown medicine".into()))?;
        if matches!(schedule.as_str(), "h" | "h1" | "x") && s.prescription_id.is_none() {
            return Err(StoreError::Invalid(format!("{name} needs a prescription (Schedule {})", schedule.to_uppercase())));
        }
        let batches: Vec<(String, String, String, i64)> =
            sqlx::query_as(&tx.sql("SELECT id, batch_no, expiry, on_hand FROM batches WHERE medicine_id = ? AND on_hand > 0 AND deleted_at IS NULL"))
                .bind(&l.medicine_id)
                .fetch_all(&mut *tx.tx)
                .await?;
        let batches: Vec<Batch> = batches.into_iter().map(|(id, batch_no, expiry, on_hand)| Batch { id, batch_no, expiry, on_hand }).collect();
        let picks = fefo(&batches, l.qty, &day).map_err(|e| StoreError::Conflict(format!("{name}: {e}")))?;
        for p in picks {
            lines.push(LineIn {
                line: Line { name: format!("{name} (batch {})", p.batch_no), unit_price: Paise(mrp), qty: p.qty, gst_pct: gst, price_includes_gst: true },
                service_id: None,
                medicine_id: Some(l.medicine_id.clone()),
                batch_id: Some(p.batch_id.clone()),
                doctor_id: None,
            });
            moves.push((p.batch_id, p.qty));
        }
    }
    let (bill_id, bill_no, t) = billing::insert_bill(tx, "pharmacy", s.patient_id.as_deref(), None, None, s.discount_pct, &lines, user_id).await?;
    for (batch_id, qty) in moves {
        // Guarded: never below zero even if two counters sell the last strip at once.
        let q = tx.sql("UPDATE batches SET on_hand = on_hand - ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND on_hand >= ?");
        let (hlc, dev) = (tx.hlc(), tx.device());
        let r = sqlx::query(&q).bind(qty).bind(hlc).bind(dev).bind(&batch_id).bind(qty).execute(&mut *tx.tx).await?;
        if r.rows_affected() != 1 {
            return Err(StoreError::Conflict("Stock changed while billing. Try again.".into()));
        }
        let mid = clinicflow_domain::new_id();
        let q = tx.sql("INSERT INTO stock_moves (id, batch_id, qty, reason, ref_id, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, 'sale', ?, ?, 1, ?, ?)");
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(&mid).bind(&batch_id).bind(-qty).bind(&bill_id).bind(now_ms()).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
        tx.log("stock_moves", &mid, "insert", &json!({"batch_id": batch_id, "qty": -qty, "bill_id": bill_id})).await?;
    }
    if let Some(rx) = &s.prescription_id {
        let q = tx.sql("UPDATE prescriptions SET status = 'dispensed', dispensed_bill_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND status = 'waiting'");
        let (hlc, dev) = (tx.hlc(), tx.device());
        let r = sqlx::query(&q).bind(&bill_id).bind(hlc).bind(dev).bind(rx).execute(&mut *tx.tx).await?;
        if r.rows_affected() != 1 {
            return Err(StoreError::Conflict("This prescription was already billed".into()));
        }
        tx.log("prescriptions", rx, "update", &json!({"status": "dispensed", "bill_id": bill_id})).await?;
    }
    let mut out = BillOut {
        bill_id: bill_id.clone(),
        bill_no,
        total: t.total.0,
        gst: t.gst.0,
        discount: t.discount.0,
        round_off: t.round_off.0,
        paid: 0,
        balance: t.total.0,
        receipt_no: None,
        change: None,
        billed_to: None,
    };
    if let Some(p) = &s.payment {
        let paid = billing::pay(tx, s.patient_id.as_deref(), std::slice::from_ref(&bill_id), false, p, user_id, "pharmacy").await?;
        out.paid = paid.amount;
        out.balance = out.total - paid.amount;
        out.receipt_no = Some(paid.receipt_no.clone());
        out.change = paid.change;
        if let Some(pid) = &s.patient_id {
            billing::queue_receipt(tx, pid, &paid.receipt_no, paid.amount).await?;
        }
    }
    Ok(out)
}
