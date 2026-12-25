//! Pharmacy counter (today's `medicines`, `stock_batches`, `stock`, `stock_movements`, `pharmacy_orders`,
//! `medication_dispenses`, `sales`, `sale_items`): prescriptions waiting, medicine search with stock, and the sale
//! (first expiry first out, from the clinic's sellable location).

use super::billing::{self, Header, InvoiceOut, LineIn, PaymentIn};
use super::reservations;
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::billing::{Line, check_discount};
use clinicflow_domain::pharmacy::{Batch, fefo};
use clinicflow_domain::{Paise, numbering};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Medicine {
    pub id: String,
    pub code: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub form: String,
    pub pack_size: i64,
    pub unit: String,
    /// Per unit: the batch sold next, else the medicine's default MRP.
    pub mrp: i64,
    pub tax_rate: i64,
    pub schedule: String,
    pub in_stock: i64,
    /// Batch that would be sold first, and its expiry.
    pub next_batch: Option<String>,
    pub next_expiry: Option<String>,
}

/// Stock this clinic can sell: its sellable locations, unexpired active batches. Binds the day, then the clinic.
const SELLABLE: &str = "FROM stock s JOIN stock_batches b ON b.id = s.batch_id JOIN inventory_locations l ON l.id = s.location_id \
    WHERE s.medicine_id = m.id AND s.qty_available > 0 AND l.is_sellable = 1 AND b.status = 'active' AND b.expiry_date > ? AND s.deleted_at IS NULL \
    AND l.warehouse_id IN (SELECT w.id FROM warehouses w WHERE w.clinic_id = ?)";

/// The whole barcode, as a scanner types it.
pub(crate) const BARCODE: &str = "EXISTS (SELECT 1 FROM medicine_barcodes bc WHERE bc.medicine_id = m.id AND bc.barcode = ? AND bc.deleted_at IS NULL)";

fn med_sql() -> String {
    format!(
        "SELECT m.id, m.code, m.name, m.generic_name, m.form, m.pack_size, m.unit, \
         COALESCE((SELECT b.mrp {SELLABLE} ORDER BY b.expiry_date LIMIT 1), m.default_mrp, 0) AS mrp, m.tax_rate, m.schedule, \
         CAST(COALESCE((SELECT SUM(s.qty_available) {SELLABLE}), 0) AS BIGINT) AS in_stock, \
         (SELECT b.batch_no {SELLABLE} ORDER BY b.expiry_date LIMIT 1) AS next_batch, \
         (SELECT b.expiry_date {SELLABLE} ORDER BY b.expiry_date LIMIT 1) AS next_expiry \
         FROM medicines m WHERE m.is_active = 1 AND m.deleted_at IS NULL"
    )
}

pub async fn search(db: &Db, clinic_id: &str, q: &str, limit: i64) -> Result<Vec<Medicine>> {
    let d = today();
    let like = format!("%{}%", q.trim().to_lowercase());
    let sql = db.sql(&format!(
        "{} AND (LOWER(m.name) LIKE ? OR LOWER(COALESCE(m.generic_name, '')) LIKE ? OR LOWER(m.code) LIKE ? OR {BARCODE}) ORDER BY m.name LIMIT ?",
        med_sql()
    ));
    let mut query = sqlx::query_as(&sql);
    for _ in 0..4 {
        query = query.bind(&d).bind(clinic_id);
    }
    Ok(query.bind(&like).bind(&like).bind(&like).bind(q.trim()).bind(limit).fetch_all(db.pool()).await?)
}

async fn medicine(db: &Db, clinic_id: &str, id: &str) -> Result<Option<Medicine>> {
    let d = today();
    let sql = db.sql(&format!("{} AND m.id = ?", med_sql()));
    let mut query = sqlx::query_as(&sql);
    for _ in 0..4 {
        query = query.bind(&d).bind(clinic_id);
    }
    Ok(query.bind(id).fetch_optional(db.pool()).await?)
}

#[derive(Debug, Clone, Serialize)]
pub struct RxItem {
    pub id: String,
    pub medicine_name: String,
    /// Morning-noon-night, e.g. `1-0-1`.
    pub frequency: String,
    pub duration_days: i64,
    pub instructions: String,
    /// Units to give: dose per day × days.
    pub quantity: i64,
    /// `None` when the doctor typed a medicine that is not in the list: the pharmacist chooses what to give.
    pub medicine: Option<Medicine>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RxCard {
    /// The prescription.
    pub id: String,
    pub prescription_no: Option<String>,
    pub pharmacy_order_id: String,
    pub encounter_id: Option<String>,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: Option<String>,
    pub flags: String,
    pub practitioner_name: Option<String>,
    pub created_at: i64,
    /// Kept aside until then; `None` when nothing is.
    pub held_until: Option<i64>,
    pub items: Vec<RxItem>,
}

#[derive(sqlx::FromRow)]
struct RxRow {
    id: String,
    prescription_no: Option<String>,
    order_id: String,
    encounter_id: Option<String>,
    patient_id: String,
    patient_name: String,
    birth_date: Option<String>,
    mrn: String,
    token: Option<String>,
    flags: String,
    practitioner_name: Option<String>,
    created_at: i64,
}

#[derive(sqlx::FromRow)]
struct ItemRow {
    id: String,
    medicine_id: Option<String>,
    medicine_name: String,
    frequency: Option<String>,
    duration_days: Option<i64>,
    quantity: Option<i64>,
    instructions: Option<String>,
}

/// Prescriptions waiting at this clinic's pharmacy (pending pharmacy orders), oldest first.
pub async fn waiting(db: &Db, clinic_id: &str) -> Result<Vec<RxCard>> {
    let rows: Vec<RxRow> = sqlx::query_as(&db.sql(
        "SELECT r.id, r.prescription_no, o.id AS order_id, o.encounter_id, p.id AS patient_id, p.full_name AS patient_name, p.birth_date, p.mrn, t.token_no AS token, p.flags, \
         d.name AS practitioner_name, o.created_at \
         FROM pharmacy_orders o JOIN prescriptions r ON r.id = o.prescription_id JOIN patients p ON p.id = o.patient_id \
         LEFT JOIN practitioners d ON d.id = r.practitioner_id LEFT JOIN queue_tokens t ON t.encounter_id = o.encounter_id AND t.deleted_at IS NULL \
         WHERE o.clinic_id = ? AND o.status IN ('pending', 'reserved') AND o.deleted_at IS NULL ORDER BY o.created_at",
    ))
    .bind(clinic_id)
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let items: Vec<ItemRow> = sqlx::query_as(&db.sql(
            "SELECT id, medicine_id, medicine_name, frequency, duration_days, quantity, instructions FROM prescription_items WHERE prescription_id = ? AND deleted_at IS NULL ORDER BY sort",
        ))
        .bind(&r.id)
        .fetch_all(db.pool())
        .await?;
        let held = reservations::held(db, &r.order_id).await?;
        let mut list = Vec::new();
        for i in items {
            let mut medicine = match &i.medicine_id {
                Some(m) => medicine(db, clinic_id, m).await?,
                None => None,
            };
            // What is kept for this patient is theirs to have, on top of the shelf.
            if let Some(m) = &mut medicine {
                let mine: Vec<_> = held.iter().filter(|h| h.medicine_id == m.id).collect();
                m.in_stock += mine.iter().map(|h| h.quantity).sum::<i64>();
                if let Some(h) = mine.first().filter(|h| m.next_expiry.as_ref().is_none_or(|e| h.expiry_date <= *e)) {
                    (m.mrp, m.next_batch, m.next_expiry) = (h.mrp, Some(h.batch_no.clone()), Some(h.expiry_date.clone()));
                }
            }
            list.push(RxItem {
                id: i.id,
                medicine_name: i.medicine_name,
                frequency: i.frequency.unwrap_or_default(),
                duration_days: i.duration_days.unwrap_or(0),
                instructions: i.instructions.unwrap_or_default(),
                quantity: i.quantity.unwrap_or(1),
                medicine,
            });
        }
        out.push(RxCard {
            id: r.id,
            prescription_no: r.prescription_no,
            pharmacy_order_id: r.order_id,
            encounter_id: r.encounter_id,
            patient_id: r.patient_id,
            patient_name: r.patient_name,
            age: r.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today())),
            mrn: r.mrn,
            token: r.token,
            flags: r.flags,
            practitioner_name: r.practitioner_name,
            created_at: r.created_at,
            held_until: held.iter().map(|h| h.expires_at).min(),
            items: list,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaleLine {
    pub medicine_id: String,
    #[serde(alias = "qty")]
    pub quantity: i64,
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

/// The clinic's default sellable location (its pharmacy shelf).
pub(crate) async fn counter_location(tx: &mut Tx, clinic_id: &str) -> Result<String> {
    let loc: Option<String> = sqlx::query_scalar(&tx.sql(
        "SELECT l.id FROM inventory_locations l JOIN warehouses w ON w.id = l.warehouse_id \
         WHERE w.clinic_id = ? AND l.is_sellable = 1 AND l.is_active = 1 AND l.deleted_at IS NULL ORDER BY l.is_default DESC, l.code LIMIT 1",
    ))
    .bind(clinic_id)
    .fetch_optional(&mut *tx.tx)
    .await?;
    loc.ok_or_else(|| StoreError::Invalid("This clinic has no pharmacy stock location".into()))
}

struct Pick {
    medicine_id: String,
    batch_id: String,
    qty: i64,
    mrp: i64,
    tax: i64,
}

/// Sell: pick batches first-expiry-first-out, move stock, invoice at MRP (GST included), take payment. With a
/// prescription, its pharmacy order is dispensed.
pub async fn sell(tx: &mut Tx, s: &Sale, user_id: &str, clinic_id: &str, is_admin: bool, max_discount_pct: i64) -> Result<InvoiceOut> {
    if s.lines.is_empty() {
        return Err(StoreError::Invalid("Nothing on the bill".into()));
    }
    if s.payment.is_none() && s.patient_id.is_none() {
        return Err(StoreError::Invalid("Pick a patient to add this to their account".into()));
    }
    check_discount(s.discount_pct, max_discount_pct, is_admin).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let day = today();
    let location = counter_location(tx, clinic_id).await?;
    if let Some(rx) = &s.prescription_id {
        let order: Option<String> =
            sqlx::query_scalar(&tx.sql("SELECT id FROM pharmacy_orders WHERE prescription_id = ? AND status = 'reserved' AND deleted_at IS NULL"))
                .bind(rx)
                .fetch_optional(&mut *tx.tx)
                .await?;
        if let Some(o) = order {
            reservations::put_back(tx, &o, "consumed", user_id).await?;
        }
    }
    let mut lines = Vec::new();
    let mut picks = Vec::new();
    for l in &s.lines {
        if l.quantity < 1 {
            return Err(StoreError::Invalid("Quantity must be at least 1".into()));
        }
        let m: Option<(String, i64, String, i64)> = sqlx::query_as(
            &tx.sql("SELECT name, tax_rate, schedule, requires_prescription FROM medicines WHERE id = ? AND is_active = 1 AND deleted_at IS NULL"),
        )
        .bind(&l.medicine_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (name, tax, schedule, needs_rx) = m.ok_or_else(|| StoreError::Invalid("Unknown medicine".into()))?;
        if (needs_rx == 1 || matches!(schedule.as_str(), "h" | "h1" | "x")) && s.prescription_id.is_none() {
            return Err(StoreError::Invalid(format!("{name} needs a prescription (Schedule {})", schedule.to_uppercase())));
        }
        let rows: Vec<(String, String, String, i64, i64)> = sqlx::query_as(&tx.sql(
            "SELECT b.id, b.batch_no, b.expiry_date, s.qty_available, b.mrp FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
             WHERE s.location_id = ? AND s.medicine_id = ? AND s.qty_available > 0 AND b.status = 'active' AND s.deleted_at IS NULL",
        ))
        .bind(&location)
        .bind(&l.medicine_id)
        .fetch_all(&mut *tx.tx)
        .await?;
        let mrp: HashMap<String, i64> = rows.iter().map(|r| (r.0.clone(), r.4)).collect();
        let batches: Vec<Batch> = rows.into_iter().map(|(id, batch_no, expiry, on_hand, _)| Batch { id, batch_no, expiry, on_hand }).collect();
        for p in fefo(&batches, l.quantity, &day).map_err(|e| StoreError::Conflict(format!("{name}: {e}")))? {
            let price = mrp.get(&p.batch_id).copied().unwrap_or(0);
            lines.push(LineIn {
                line: Line { name: format!("{name} (batch {})", p.batch_no), unit_price: Paise(price), qty: p.qty, gst_pct: tax, price_includes_gst: true },
                service_id: None,
                medicine_id: Some(l.medicine_id.clone()),
                batch_id: Some(p.batch_id.clone()),
                practitioner_id: None,
                health_package_id: None,
            });
            picks.push(Pick { medicine_id: l.medicine_id.clone(), batch_id: p.batch_id, qty: p.qty, mrp: price, tax });
        }
    }
    let encounter: Option<String> = match &s.prescription_id {
        Some(rx) => sqlx::query_scalar(&tx.sql("SELECT encounter_id FROM prescriptions WHERE id = ?")).bind(rx).fetch_optional(&mut *tx.tx).await?,
        None => None,
    };
    let header = Header {
        source_module: "pharmacy",
        clinic_id,
        patient_id: s.patient_id.as_deref(),
        encounter_id: encounter.as_deref(),
        credit_account_id: None,
        discount_pct: s.discount_pct,
        user_id,
    };
    let (invoice_id, invoice_no, t) = billing::issue_invoice(tx, None, &header, &lines).await?;
    let now = now_ms();
    let sale_id = clinicflow_domain::new_id();
    let sale_no = tx.issue_number(numbering::SALE, clinic_id).await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO sales (id, clinic_id, location_id, patient_id, sale_no, prescription_id, status, subtotal, tax_total, total, invoice_id, sold_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, 'completed', ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&sale_id)
    .bind(clinic_id)
    .bind(&location)
    .bind(&s.patient_id)
    .bind(&sale_no)
    .bind(&s.prescription_id)
    .bind(t.subtotal.0)
    .bind(t.gst.0)
    .bind(t.total.0)
    .bind(&invoice_id)
    .bind(user_id)
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("sales", &sale_id, "insert", &json!({"sale_no": sale_no, "invoice_id": invoice_id, "total": t.total.0})).await?;
    let order: Option<String> = match &s.prescription_id {
        Some(rx) => {
            let q = tx.sql(
                "UPDATE pharmacy_orders SET status = 'dispensed', location_id = ?, dispensed_at = ?, dispensed_by = ?, version = version + 1, updated_at = ?, updated_by_device = ? \
                 WHERE prescription_id = ? AND status IN ('pending', 'reserved') RETURNING id",
            );
            let (hlc, dev) = (tx.hlc(), tx.device());
            let id: Option<String> =
                sqlx::query_scalar(&q).bind(&location).bind(now).bind(user_id).bind(hlc).bind(dev).bind(rx).fetch_optional(&mut *tx.tx).await?;
            let id = id.ok_or_else(|| StoreError::Conflict("This prescription was already billed".into()))?;
            tx.log("pharmacy_orders", &id, "update", &json!({"status": "dispensed", "sale_id": sale_id})).await?;
            Some(id)
        }
        None => None,
    };
    let patient = s.patient_id.clone();
    for (p, lt) in picks.iter().zip(&t.lines) {
        // Guarded: never below zero even if two counters sell the last strip at once.
        let q = tx.sql(
            "UPDATE stock SET qty_available = qty_available - ?, version = version + 1, updated_at = ?, updated_by_device = ? \
             WHERE location_id = ? AND batch_id = ? AND qty_available >= ? RETURNING qty_available",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        let left: Option<i64> =
            sqlx::query_scalar(&q).bind(p.qty).bind(hlc).bind(dev).bind(&location).bind(&p.batch_id).bind(p.qty).fetch_optional(&mut *tx.tx).await?;
        let left = left.ok_or_else(|| StoreError::Conflict("Stock changed while billing. Try again.".into()))?;
        let mid = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql(
            "INSERT INTO stock_movements (id, location_id, batch_id, medicine_id, type, bucket, quantity, balance_after, reference_type, reference_id, user_id, created_at, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, 'available', ?, ?, 'sale', ?, ?, ?, 1, ?, ?)",
        ))
        .bind(&mid)
        .bind(&location)
        .bind(&p.batch_id)
        .bind(&p.medicine_id)
        .bind(if order.is_some() { "dispense" } else { "sale" })
        .bind(-p.qty)
        .bind(left)
        .bind(&sale_id)
        .bind(user_id)
        .bind(now)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("stock_movements", &mid, "insert", &json!({"batch_id": p.batch_id, "quantity": -p.qty, "sale_id": sale_id})).await?;
        let sid = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql(
            "INSERT INTO sale_items (id, sale_id, medicine_id, batch_id, quantity, returned_quantity, unit_price, tax_rate, line_total, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, 0, ?, ?, ?, 1, ?, ?)",
        ))
        .bind(&sid)
        .bind(&sale_id)
        .bind(&p.medicine_id)
        .bind(&p.batch_id)
        .bind(p.qty)
        .bind(p.mrp)
        .bind(p.tax)
        .bind(lt.total.0)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("sale_items", &sid, "insert", &json!({"sale_id": sale_id, "medicine_id": p.medicine_id, "quantity": p.qty})).await?;
        if let (Some(o), Some(pid)) = (&order, &patient) {
            let item: Option<String> =
                sqlx::query_scalar(&tx.sql("SELECT id FROM pharmacy_order_items WHERE pharmacy_order_id = ? AND medicine_id = ? LIMIT 1"))
                    .bind(o)
                    .bind(&p.medicine_id)
                    .fetch_optional(&mut *tx.tx)
                    .await?;
            if let Some(i) = &item {
                let q = tx.sql(
                    "UPDATE pharmacy_order_items SET dispensed_quantity = dispensed_quantity + ?, status = 'dispensed', version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
                );
                let (hlc, dev) = (tx.hlc(), tx.device());
                sqlx::query(&q).bind(p.qty).bind(hlc).bind(dev).bind(i).execute(&mut *tx.tx).await?;
            }
            let did = clinicflow_domain::new_id();
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&tx.sql(
                "INSERT INTO medication_dispenses (id, clinic_id, patient_id, pharmacy_order_item_id, sale_id, medicine_id, batch_id, quantity, unit_price, dispensed_by, dispensed_at, version, updated_at, updated_by_device) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
            ))
            .bind(&did)
            .bind(clinic_id)
            .bind(pid)
            .bind(&item)
            .bind(&sale_id)
            .bind(&p.medicine_id)
            .bind(&p.batch_id)
            .bind(p.qty)
            .bind(p.mrp)
            .bind(user_id)
            .bind(now)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
            tx.log("medication_dispenses", &did, "insert", &json!({"pharmacy_order_item_id": item, "batch_id": p.batch_id, "quantity": p.qty})).await?;
        }
    }
    let mut taken = std::collections::BTreeMap::<&str, i64>::new();
    for p in &picks {
        *taken.entry(&p.medicine_id).or_default() += p.qty;
    }
    for (medicine, qty) in taken {
        super::stock_alerts::went_low(tx, clinic_id, &location, medicine, qty).await?;
    }
    let mut out = InvoiceOut {
        invoice_id: invoice_id.clone(),
        invoice_no,
        total: t.total.0,
        tax_total: t.gst.0,
        discount_total: t.discount.0,
        rounding: t.round_off.0,
        amount_paid: 0,
        balance: t.total.0,
        receipt_no: None,
        change: None,
        billed_to: None,
    };
    if let Some(p) = &s.payment {
        let paid = billing::pay(tx, clinic_id, s.patient_id.as_deref(), std::slice::from_ref(&invoice_id), false, p, user_id, "pharmacy").await?;
        out.amount_paid = paid.amount;
        out.balance = out.total - paid.amount;
        out.receipt_no = Some(paid.receipt_no.clone());
        out.change = paid.change;
        if let Some(pid) = &s.patient_id {
            billing::queue_receipt(tx, pid, &paid.receipt_no, paid.amount).await?;
        }
    }
    super::pay_first::check_sale(tx, clinic_id, out.balance).await?;
    Ok(out)
}
