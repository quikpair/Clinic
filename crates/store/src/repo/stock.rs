//! Pharmacy stock back office (mock-up docs/mockups/pharmacy-stock.html, port step 7a; today's docs/pharmacy.md):
//! what is on the shelf, goods received from a supplier's bill, corrections with a reason, expiry, suppliers' accounts
//! (bills, payments, returns). Every change of a quantity goes through [`post`], which writes the movement.

use super::central::{LEVEL, REFILL};
use super::lab::{V, insert, update};
use super::pharmacy::BARCODE;
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::{new_id, numbering};
use serde::{Deserialize, Serialize};
use serde_json::json;

const BUCKETS: [&str; 4] = ["available", "reserved", "damaged", "quarantine"];

/// Change one batch's quantities at a location and record one movement per bucket changed. Refuses to go below zero
/// (adding is always allowed: sync can leave a count below zero until the shelf is counted).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn post(
    tx: &mut Tx,
    location_id: &str,
    batch_id: &str,
    medicine_id: &str,
    deltas: &[(&str, i64)],
    kind: &str,
    reference: (Option<&str>, Option<&str>),
    reason: Option<&str>,
    user_id: &str,
) -> Result<()> {
    let existing: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM stock WHERE location_id = ? AND batch_id = ? AND deleted_at IS NULL"))
        .bind(location_id)
        .bind(batch_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let stock_id = match existing {
        Some(id) => id,
        None => {
            let id = new_id();
            let zero = V::N(Some(0));
            insert(
                tx,
                "stock",
                &id,
                &[
                    ("location_id", V::T(Some(location_id))),
                    ("batch_id", V::T(Some(batch_id))),
                    ("medicine_id", V::T(Some(medicine_id))),
                    ("qty_available", V::N(Some(0))),
                    ("qty_reserved", V::N(Some(0))),
                    ("qty_damaged", V::N(Some(0))),
                    ("qty_quarantine", V::N(Some(0))),
                    ("qty_in_transit", zero),
                ],
            )
            .await?;
            id
        }
    };
    let now = now_ms();
    for (bucket, delta) in deltas {
        if *delta == 0 {
            continue;
        }
        if !BUCKETS.contains(bucket) {
            return Err(StoreError::Invalid(format!("Unknown stock state {bucket}")));
        }
        let col = format!("qty_{bucket}");
        let (hlc, dev) = (tx.hlc(), tx.device());
        let left: Option<i64> = sqlx::query_scalar(&tx.sql(&format!(
            "UPDATE stock SET {col} = {col} + ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND (? >= 0 OR {col} + ? >= 0) RETURNING {col}"
        )))
        .bind(delta)
        .bind(hlc)
        .bind(dev)
        .bind(&stock_id)
        .bind(delta)
        .bind(delta)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let left = left.ok_or_else(|| StoreError::Conflict("Not enough stock in this batch".into()))?;
        tx.log("stock", &stock_id, "update", &json!({col.clone(): left})).await?;
        insert(
            tx,
            "stock_movements",
            &new_id(),
            &[
                ("location_id", V::T(Some(location_id))),
                ("batch_id", V::T(Some(batch_id))),
                ("medicine_id", V::T(Some(medicine_id))),
                ("type", V::T(Some(kind))),
                ("bucket", V::T(Some(bucket))),
                ("quantity", V::N(Some(*delta))),
                ("balance_after", V::N(Some(left))),
                ("reference_type", V::T(reference.0)),
                ("reference_id", V::T(reference.1)),
                ("reason", V::T(reason)),
                ("user_id", V::T(Some(user_id))),
                ("created_at", V::N(Some(now))),
            ],
        )
        .await?;
    }
    Ok(())
}

/// The clinic's counter shelf; made on first use for a clinic that has none (today's app makes it with the clinic).
pub(crate) async fn counter_location(tx: &mut Tx, clinic_id: &str) -> Result<String> {
    if let Ok(id) = super::pharmacy::counter_location(tx, clinic_id).await {
        return Ok(id);
    }
    let code: Option<String> = sqlx::query_scalar(&tx.sql("SELECT code FROM clinics WHERE id = ?")).bind(clinic_id).fetch_optional(&mut *tx.tx).await?;
    let code = code.ok_or(StoreError::NotFound)?;
    let wh = new_id();
    insert(
        tx,
        "warehouses",
        &wh,
        &[
            ("clinic_id", V::T(Some(clinic_id))),
            ("code", V::T(Some(&format!("{code}-PH")))),
            ("name", V::T(Some("Pharmacy"))),
            ("type", V::T(Some("clinic_store"))),
            ("is_active", V::N(Some(1))),
        ],
    )
    .await?;
    let loc = new_id();
    for (id, c, name, sellable) in [(loc.clone(), "SHELF", "Main shelf", 1), (new_id(), "QUAR", "Quarantine", 0)] {
        insert(
            tx,
            "inventory_locations",
            &id,
            &[
                ("warehouse_id", V::T(Some(&wh))),
                ("code", V::T(Some(c))),
                ("name", V::T(Some(name))),
                ("is_sellable", V::N(Some(sellable))),
                ("is_default", V::N(Some(sellable))),
                ("is_active", V::N(Some(1))),
            ],
        )
        .await?;
    }
    Ok(loc)
}

/// `YYYY-MM` (as on the strip) → the month's last day; `YYYY-MM-DD` as it is.
pub fn expiry_day(s: &str) -> Option<String> {
    let s = s.trim();
    let y: i32 = s.get(..4)?.parse().ok()?;
    let m: u32 = s.get(5..7)?.parse().ok()?;
    if !(1..=12).contains(&m) || s.get(4..5) != Some("-") {
        return None;
    }
    if s.len() == 10 {
        let d: u32 = s.get(8..10)?.parse().ok()?;
        return (1..=31).contains(&d).then(|| s.to_string());
    }
    if s.len() != 7 {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let last = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    Some(format!("{y:04}-{m:02}-{last:02}"))
}

fn plus_days(day: &str, days: i64) -> String {
    let ms = crate::db::day_ms(day) + days * 86_400_000;
    crate::day_of(ms)
}

// ---------------------------------------------------------------- the shelf

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Row {
    pub id: String,
    pub code: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub form: String,
    pub pack_size: i64,
    pub unit: String,
    pub schedule: String,
    pub tax_rate: i64,
    /// This clinic's own level, else the medicine's.
    pub reorder_level: i64,
    pub refill_to: Option<i64>,
    pub reorder_quantity: i64,
    pub hsn_code: Option<String>,
    /// Per unit, for stock that has no price of its own.
    pub default_mrp: Option<i64>,
    pub on_shelf: i64,
    pub set_aside: i64,
    /// Units past their date still on the shelf; never sold.
    pub expired: i64,
    /// Per unit, paise.
    pub mrp: i64,
    pub value_cost: i64,
    pub value_mrp: i64,
    pub next_batch: Option<String>,
    pub next_expiry: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Shelf {
    pub rows: Vec<Row>,
    pub medicines: i64,
    pub low: i64,
    pub expiring: i64,
    pub value_cost: i64,
    pub value_mrp: i64,
}

/// Every active medicine with what the clinic's counter location holds. `filter`: all | low | expiring.
pub async fn shelf(db: &Db, clinic_id: &str, q: &str, filter: &str) -> Result<Shelf> {
    let mut tx = db.begin().await?;
    let loc = counter_location(&mut tx, clinic_id).await?;
    tx.commit().await?;
    let d = today();
    let soon = plus_days(&d, 90);
    let s = "FROM stock s JOIN stock_batches b ON b.id = s.batch_id WHERE s.medicine_id = m.id AND s.location_id = ? AND s.deleted_at IS NULL";
    let sql = db.sql(&format!(
        "SELECT m.id, m.code, m.name, m.generic_name, m.form, m.pack_size, m.unit, m.schedule, m.tax_rate, {LEVEL} AS reorder_level, {REFILL} AS refill_to, m.reorder_quantity, m.hsn_code, m.default_mrp, \
         CAST(COALESCE((SELECT SUM(s.qty_available) {s} AND b.status = 'active' AND b.expiry_date > ?), 0) AS BIGINT) AS on_shelf, \
         CAST(COALESCE((SELECT SUM(s.qty_damaged + s.qty_quarantine) {s}), 0) AS BIGINT) AS set_aside, \
         CAST(COALESCE((SELECT SUM(s.qty_available) {s} AND b.expiry_date <= ?), 0) AS BIGINT) AS expired, \
         COALESCE((SELECT b.mrp {s} AND s.qty_available > 0 AND b.status = 'active' AND b.expiry_date > ? ORDER BY b.expiry_date LIMIT 1), m.default_mrp, 0) AS mrp, \
         CAST(COALESCE((SELECT SUM((s.qty_available + s.qty_reserved) * b.purchase_price) {s}), 0) AS BIGINT) AS value_cost, \
         CAST(COALESCE((SELECT SUM((s.qty_available + s.qty_reserved) * b.mrp) {s}), 0) AS BIGINT) AS value_mrp, \
         (SELECT b.batch_no {s} AND s.qty_available > 0 AND b.status = 'active' AND b.expiry_date > ? ORDER BY b.expiry_date LIMIT 1) AS next_batch, \
         (SELECT b.expiry_date {s} AND s.qty_available > 0 AND b.status = 'active' AND b.expiry_date > ? ORDER BY b.expiry_date LIMIT 1) AS next_expiry \
         FROM medicines m WHERE m.is_active = 1 AND m.deleted_at IS NULL \
         AND (LOWER(m.name) LIKE ? OR LOWER(COALESCE(m.generic_name, '')) LIKE ? OR LOWER(m.code) LIKE ? OR {BARCODE}) ORDER BY m.name"
    ));
    let like = format!("%{}%", q.trim().to_lowercase());
    let rows: Vec<Row> = sqlx::query_as(&sql)
        .bind(clinic_id)
        .bind(clinic_id)
        .bind(&loc)
        .bind(&d)
        .bind(&loc)
        .bind(&loc)
        .bind(&d)
        .bind(&loc)
        .bind(&d)
        .bind(&loc)
        .bind(&loc)
        .bind(&loc)
        .bind(&d)
        .bind(&loc)
        .bind(&d)
        .bind(&like)
        .bind(&like)
        .bind(&like)
        .bind(q.trim())
        .fetch_all(db.pool())
        .await?;
    let is_low = |r: &Row| r.on_shelf <= r.reorder_level;
    let is_soon = |r: &Row| r.expired > 0 || r.next_expiry.as_deref().is_some_and(|e| e <= soon.as_str());
    let (low, expiring) = (rows.iter().filter(|r| is_low(r)).count() as i64, rows.iter().filter(|r| is_soon(r)).count() as i64);
    let (value_cost, value_mrp) = rows.iter().fold((0, 0), |(c, m), r| (c + r.value_cost, m + r.value_mrp));
    let medicines = rows.len() as i64;
    let mut rows: Vec<Row> = match filter {
        "low" => rows.into_iter().filter(is_low).collect(),
        "expiring" => rows.into_iter().filter(is_soon).collect(),
        _ => rows,
    };
    if filter == "expiring" {
        rows.sort_by(|a, b| (a.expired == 0, &a.next_expiry).cmp(&(b.expired == 0, &b.next_expiry)));
    }
    Ok(Shelf { rows, medicines, low, expiring, value_cost, value_mrp })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BatchRow {
    pub id: String,
    pub batch_no: String,
    pub expiry_date: String,
    pub mrp: i64,
    pub purchase_price: i64,
    pub status: String,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub available: i64,
    pub damaged: i64,
    pub quarantine: i64,
    pub reserved: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Movement {
    pub id: String,
    pub batch_no: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub bucket: String,
    pub quantity: i64,
    pub balance_after: i64,
    pub reason: Option<String>,
    pub reference_type: Option<String>,
    pub user_name: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MedicineStock {
    pub medicine: Row,
    pub barcodes: Vec<String>,
    pub batches: Vec<BatchRow>,
    pub movements: Vec<Movement>,
}

pub async fn medicine(db: &Db, clinic_id: &str, id: &str) -> Result<MedicineStock> {
    let all = shelf(db, clinic_id, "", "all").await?;
    let medicine = all.rows.into_iter().find(|r| r.id == id).ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    let loc = counter_location(&mut tx, clinic_id).await?;
    tx.commit().await?;
    let batches = sqlx::query_as(&db.sql(
        "SELECT b.id, b.batch_no, b.expiry_date, b.mrp, b.purchase_price, b.status, b.supplier_id, sp.name AS supplier_name, \
         s.qty_available AS available, s.qty_damaged AS damaged, s.qty_quarantine AS quarantine, s.qty_reserved AS reserved \
         FROM stock s JOIN stock_batches b ON b.id = s.batch_id LEFT JOIN suppliers sp ON sp.id = b.supplier_id \
         WHERE s.medicine_id = ? AND s.location_id = ? AND s.deleted_at IS NULL \
         AND (s.qty_available + s.qty_damaged + s.qty_quarantine + s.qty_reserved) > 0 ORDER BY b.expiry_date",
    ))
    .bind(id)
    .bind(&loc)
    .fetch_all(db.pool())
    .await?;
    let movements = sqlx::query_as(&db.sql(
        "SELECT mv.id, b.batch_no, mv.type, mv.bucket, mv.quantity, mv.balance_after, mv.reason, mv.reference_type, u.name AS user_name, mv.created_at \
         FROM stock_movements mv JOIN stock_batches b ON b.id = mv.batch_id LEFT JOIN users u ON u.id = mv.user_id \
         WHERE mv.medicine_id = ? AND mv.location_id = ? ORDER BY mv.created_at DESC, mv.id DESC LIMIT 60",
    ))
    .bind(id)
    .bind(&loc)
    .fetch_all(db.pool())
    .await?;
    let barcodes =
        sqlx::query_scalar(&db.sql("SELECT barcode FROM medicine_barcodes WHERE medicine_id = ? AND deleted_at IS NULL ORDER BY created_at, barcode"))
            .bind(id)
            .fetch_all(db.pool())
            .await?;
    Ok(MedicineStock { medicine, barcodes, batches, movements })
}

// ---------------------------------------------------------------- catalog

#[derive(Debug, Clone, Deserialize)]
pub struct NewMedicine {
    pub name: String,
    #[serde(default)]
    pub generic_name: Option<String>,
    #[serde(default = "tablet")]
    pub form: String,
    pub pack_size: i64,
    #[serde(default = "tab")]
    pub unit: String,
    #[serde(default = "twelve")]
    pub tax_rate: i64,
    /// otc | g | h | h1 | x
    #[serde(default = "otc")]
    pub schedule: String,
    #[serde(default)]
    pub reorder_level: i64,
    #[serde(default)]
    pub reorder_quantity: i64,
    /// Per pack, paise.
    #[serde(default)]
    pub mrp_per_pack: Option<i64>,
    #[serde(default)]
    pub hsn_code: Option<String>,
    /// As printed on the pack; a medicine can have several.
    #[serde(default)]
    pub barcodes: Vec<String>,
}
fn tablet() -> String {
    "tablet".into()
}
fn tab() -> String {
    "tab".into()
}
fn otc() -> String {
    "otc".into()
}
fn twelve() -> i64 {
    12
}

/// Put a new medicine in the list, or change one (`id`). A pack size or unit that stock is counted in stays.
pub async fn add_medicine(tx: &mut Tx, m: &NewMedicine) -> Result<String> {
    save_medicine(tx, None, m).await
}

pub async fn save_medicine(tx: &mut Tx, id: Option<&str>, m: &NewMedicine) -> Result<String> {
    let name = m.name.trim();
    if name.is_empty() || m.pack_size < 1 {
        return Err(StoreError::Invalid("Give the medicine's name and how many units are in a pack".into()));
    }
    if !["otc", "g", "h", "h1", "x"].contains(&m.schedule.as_str()) {
        return Err(StoreError::Invalid("Schedule must be OTC, G, H, H1 or X".into()));
    }
    if ![0, 5, 12, 18, 28].contains(&m.tax_rate) {
        return Err(StoreError::Invalid("GST must be 0, 5, 12, 18 or 28 %".into()));
    }
    let dup: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM medicines WHERE LOWER(name) = ? AND deleted_at IS NULL"))
        .bind(name.to_lowercase())
        .fetch_optional(&mut *tx.tx)
        .await?;
    if dup.is_some_and(|d| Some(d.as_str()) != id) {
        return Err(StoreError::Conflict(format!("{name} is already in the list")));
    }
    let mut cols = vec![
        ("name", V::T(Some(name))),
        ("generic_name", V::T(clean(&m.generic_name))),
        ("form", V::T(Some(&m.form))),
        ("pack_size", V::N(Some(m.pack_size))),
        ("unit", V::T(Some(&m.unit))),
        ("hsn_code", V::T(clean(&m.hsn_code))),
        ("tax_rate", V::N(Some(m.tax_rate))),
        ("schedule", V::T(Some(&m.schedule))),
        ("requires_prescription", V::N(Some(i64::from(m.schedule != "otc")))),
    ];
    if let Some(p) = m.mrp_per_pack {
        cols.push(("default_mrp", V::N(Some(p / m.pack_size))));
    }
    if let Some(id) = id {
        known_medicine(tx, id).await?;
        update(tx, "medicines", id, &cols).await?;
        return Ok(id.to_owned());
    }
    let id = new_id();
    let code: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>().to_uppercase() + &id[id.len() - 4..].to_uppercase();
    cols.extend([
        ("code", V::T(Some(&code))),
        ("storage", V::T(Some("normal"))),
        ("reorder_level", V::N(Some(m.reorder_level.max(0)))),
        ("reorder_quantity", V::N(Some(m.reorder_quantity.max(0)))),
        ("is_active", V::N(Some(1))),
    ]);
    insert(tx, "medicines", &id, &cols).await?;
    if !m.barcodes.is_empty() {
        set_barcodes(tx, &id, &m.barcodes).await?;
    }
    Ok(id)
}

async fn known_medicine(tx: &mut Tx, id: &str) -> Result<()> {
    let q = tx.sql("SELECT id FROM medicines WHERE id = ? AND deleted_at IS NULL");
    sqlx::query_scalar::<_, String>(&q).bind(id).fetch_optional(&mut *tx.tx).await?.map(|_| ()).ok_or(StoreError::NotFound)
}

/// Take a medicine nobody stocks any more off the list. What was sold and prescribed stays.
pub async fn stop_medicine(tx: &mut Tx, id: &str) -> Result<()> {
    known_medicine(tx, id).await?;
    let q = tx.sql(
        "SELECT CAST(COALESCE(SUM(qty_available + qty_reserved + qty_damaged + qty_quarantine), 0) AS BIGINT) FROM stock WHERE medicine_id = ? AND deleted_at IS NULL",
    );
    let left: i64 = sqlx::query_scalar(&q).bind(id).fetch_one(&mut *tx.tx).await?;
    if left > 0 {
        return Err(StoreError::Conflict(format!("{left} are still in stock. Sell them, send them back or write them off first.")));
    }
    update(tx, "medicines", id, &[("is_active", V::N(Some(0)))]).await
}

/// The barcodes of a medicine, all of them: ones left out are taken off. One barcode belongs to one medicine.
pub async fn set_barcodes(tx: &mut Tx, medicine_id: &str, barcodes: &[String]) -> Result<()> {
    let known: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT id FROM medicines WHERE id = ? AND deleted_at IS NULL")).bind(medicine_id).fetch_optional(&mut *tx.tx).await?;
    known.ok_or(StoreError::NotFound)?;
    let mut want: Vec<&str> = vec![];
    for b in barcodes.iter().map(|b| b.trim()).filter(|b| !b.is_empty()) {
        if b.len() > 64 || !b.chars().all(|c| c.is_ascii_graphic()) {
            return Err(StoreError::Invalid(format!("{b} is not a barcode")));
        }
        if !want.contains(&b) {
            want.push(b);
        }
    }
    let have: Vec<(String, String)> = sqlx::query_as(&tx.sql("SELECT id, barcode FROM medicine_barcodes WHERE medicine_id = ? AND deleted_at IS NULL"))
        .bind(medicine_id)
        .fetch_all(&mut *tx.tx)
        .await?;
    for (id, _) in have.iter().filter(|(_, b)| !want.contains(&b.as_str())) {
        update(tx, "medicine_barcodes", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    }
    for b in want.into_iter().filter(|b| !have.iter().any(|h| h.1 == *b)) {
        let other: Option<String> = sqlx::query_scalar(&tx.sql(
            "SELECT m.name FROM medicine_barcodes c JOIN medicines m ON m.id = c.medicine_id WHERE c.barcode = ? AND c.deleted_at IS NULL AND m.deleted_at IS NULL LIMIT 1",
        ))
        .bind(b)
        .fetch_optional(&mut *tx.tx)
        .await?;
        if let Some(name) = other {
            return Err(StoreError::Conflict(format!("Barcode {b} is already on {name}")));
        }
        let cols = [("medicine_id", V::T(Some(medicine_id))), ("barcode", V::T(Some(b))), ("created_at", V::N(Some(now_ms())))];
        insert(tx, "medicine_barcodes", &new_id(), &cols).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------- suppliers

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Supplier {
    pub id: String,
    pub name: String,
    pub gstin: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub owed: i64,
}

pub async fn suppliers(db: &Db) -> Result<Vec<Supplier>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT s.id, s.name, s.gstin, s.phone, s.address, \
         CAST(COALESCE((SELECT SUM(e.amount) FROM supplier_ledger_entries e WHERE e.supplier_id = s.id AND e.deleted_at IS NULL), 0) AS BIGINT) AS owed \
         FROM suppliers s WHERE s.is_active = 1 AND s.deleted_at IS NULL ORDER BY s.name",
    ))
    .fetch_all(db.pool())
    .await?)
}

#[derive(Debug, Clone, Deserialize)]
pub struct SupplierIn {
    pub name: String,
    #[serde(default)]
    pub gstin: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

fn clean(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

pub async fn add_supplier(tx: &mut Tx, s: &SupplierIn) -> Result<String> {
    save_supplier(tx, None, s).await
}

/// Add a supplier, or change one (`id`).
pub async fn save_supplier(tx: &mut Tx, id: Option<&str>, s: &SupplierIn) -> Result<String> {
    let name = s.name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("Give the supplier's name".into()));
    }
    if let Some(g) = clean(&s.gstin)
        && g.len() != 15
    {
        return Err(StoreError::Invalid("A GSTIN has 15 characters".into()));
    }
    let gstin = clean(&s.gstin).map(|g| g.to_uppercase());
    let mut cols = vec![("name", V::T(Some(name))), ("gstin", V::T(gstin.as_deref())), ("phone", V::T(clean(&s.phone))), ("address", V::T(clean(&s.address)))];
    if let Some(id) = id {
        let q = tx.sql("SELECT id FROM suppliers WHERE id = ? AND deleted_at IS NULL");
        let known: Option<String> = sqlx::query_scalar(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
        update(tx, "suppliers", &known.ok_or(StoreError::NotFound)?, &cols).await?;
        return Ok(id.to_owned());
    }
    let id = new_id();
    cols.extend([("is_active", V::N(Some(1))), ("created_at", V::N(Some(now_ms())))]);
    insert(tx, "suppliers", &id, &cols).await?;
    Ok(id)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Entry {
    pub id: String,
    pub kind: String,
    pub reference_no: Option<String>,
    pub amount: i64,
    pub method: Option<String>,
    pub notes: Option<String>,
    pub entry_date: String,
    pub created_at: i64,
    #[sqlx(default)]
    pub balance: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Account {
    pub supplier: Supplier,
    /// Newest first, each with what was owed after it.
    pub entries: Vec<Entry>,
    /// Unpaid bills by age (days since the bill): 0–30, 31–60, 61–90, over 90. Payments settle the oldest bills first.
    pub ageing: [i64; 4],
}

pub async fn account(db: &Db, id: &str) -> Result<Account> {
    let supplier = suppliers(db).await?.into_iter().find(|s| s.id == id).ok_or(StoreError::NotFound)?;
    let mut entries: Vec<Entry> = sqlx::query_as(&db.sql(
        "SELECT id, kind, reference_no, amount, method, notes, entry_date, created_at, CAST(0 AS BIGINT) AS balance \
         FROM supplier_ledger_entries WHERE supplier_id = ? AND deleted_at IS NULL ORDER BY entry_date, created_at",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let mut bal = 0;
    for e in &mut entries {
        bal += e.amount;
        e.balance = bal;
    }
    let ageing = age(entries.iter().map(|e| (e.amount, e.entry_date.as_str())), &today());
    entries.reverse();
    Ok(Account { supplier, entries, ageing })
}

/// What is still open on bills up to 30, 60, 90 and more days old: `(amount, day)` oldest first; payments and returns
/// (below zero) settle the oldest bills first.
pub(crate) fn age<'a>(entries: impl Iterator<Item = (i64, &'a str)> + Clone, today: &str) -> [i64; 4] {
    let mut credit: i64 = entries.clone().filter(|e| e.0 < 0).map(|e| -e.0).sum();
    let mut out = [0; 4];
    let t = crate::db::day_ms(today);
    for (amount, day) in entries.filter(|e| e.0 > 0) {
        let left = (amount - credit).max(0);
        credit = (credit - amount).max(0);
        if left == 0 {
            continue;
        }
        let days = (t - crate::db::day_ms(day)) / 86_400_000;
        out[match days {
            ..=30 => 0,
            31..=60 => 1,
            61..=90 => 2,
            _ => 3,
        }] += left;
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn ledger(
    tx: &mut Tx,
    supplier_id: &str,
    kind: &str,
    reference: (Option<&str>, Option<&str>),
    amount: i64,
    method: Option<&str>,
    notes: Option<&str>,
    day: &str,
    user_id: &str,
) -> Result<String> {
    let id = new_id();
    let account = match method {
        Some(m) => Some(super::accounts::account_for(tx, m).await?),
        None => None,
    };
    insert(
        tx,
        "supplier_ledger_entries",
        &id,
        &[
            ("supplier_id", V::T(Some(supplier_id))),
            ("kind", V::T(Some(kind))),
            ("reference_id", V::T(reference.0)),
            ("reference_no", V::T(reference.1)),
            ("amount", V::N(Some(amount))),
            ("method", V::T(method)),
            ("payment_account_id", V::T(account.as_deref())),
            ("notes", V::T(notes)),
            ("entry_date", V::T(Some(day))),
            ("created_by", V::T(Some(user_id))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    Ok(id)
}

async fn supplier_exists(tx: &mut Tx, id: &str) -> Result<()> {
    let n: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM suppliers WHERE id = ? AND deleted_at IS NULL"))
        .bind(id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if n == 0 { Err(StoreError::Invalid("Choose a supplier".into())) } else { Ok(()) }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PayIn {
    pub amount: i64,
    /// cash | upi | bank | cheque
    pub method: String,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

pub async fn pay(tx: &mut Tx, supplier_id: &str, p: &PayIn, user_id: &str) -> Result<String> {
    supplier_exists(tx, supplier_id).await?;
    if p.amount <= 0 {
        return Err(StoreError::Invalid("Give the amount paid".into()));
    }
    if !["cash", "upi", "bank", "cheque"].contains(&p.method.as_str()) {
        return Err(StoreError::Invalid("Paid by cash, UPI, bank or cheque".into()));
    }
    ledger(tx, supplier_id, "payment", (None, clean(&p.reference)), -p.amount, Some(&p.method), clean(&p.notes), &today(), user_id).await
}

// ---------------------------------------------------------------- receiving goods

#[derive(Debug, Clone, Deserialize)]
pub struct ReceiveLine {
    pub medicine_id: String,
    pub batch_no: String,
    /// `YYYY-MM` or `YYYY-MM-DD`.
    pub expiry: String,
    pub packs: i64,
    #[serde(default)]
    pub free_packs: i64,
    /// Paise.
    pub cost_per_pack: i64,
    pub mrp_per_pack: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Receive {
    pub supplier_id: String,
    pub bill_no: String,
    pub bill_date: String,
    pub lines: Vec<ReceiveLine>,
    /// Goods that came against an approved purchase order (port step 7e).
    #[serde(default)]
    pub purchase_order_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Received {
    pub id: String,
    pub receipt_no: String,
    pub subtotal: i64,
    pub tax_total: i64,
    pub total: i64,
}

pub async fn receive(tx: &mut Tx, clinic_id: &str, r: &Receive, user_id: &str) -> Result<Received> {
    supplier_exists(tx, &r.supplier_id).await?;
    let bill_no = r.bill_no.trim();
    if bill_no.is_empty() {
        return Err(StoreError::Invalid("Give the supplier's bill number".into()));
    }
    let bill_date =
        expiry_day(&r.bill_date).filter(|d| d.len() == 10 && r.bill_date.trim().len() == 10).ok_or_else(|| StoreError::Invalid("Give the bill date".into()))?;
    if bill_date > today() {
        return Err(StoreError::Invalid("The bill date is in the future".into()));
    }
    if r.lines.is_empty() {
        return Err(StoreError::Invalid("Add the medicines on the bill".into()));
    }
    let dup: i64 =
        sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM goods_receipts WHERE supplier_id = ? AND LOWER(bill_no) = ? AND deleted_at IS NULL"))
            .bind(&r.supplier_id)
            .bind(bill_no.to_lowercase())
            .fetch_one(&mut *tx.tx)
            .await?;
    if dup > 0 {
        return Err(StoreError::Conflict(format!("Bill {bill_no} from this supplier is already received")));
    }
    if let Some(po) = &r.purchase_order_id {
        super::purchasing::check_receivable(tx, po, &r.supplier_id).await?;
    }
    let loc = counter_location(tx, clinic_id).await?;
    let id = new_id();
    let receipt_no = tx.issue_number(numbering::GOODS_RECEIPT, clinic_id).await?;
    let (mut subtotal, mut tax_total) = (0_i64, 0_i64);
    let mut items = Vec::new();
    for l in &r.lines {
        let (pack, tax, name): (i64, i64, String) =
            sqlx::query_as(&tx.sql("SELECT pack_size, tax_rate, name FROM medicines WHERE id = ? AND deleted_at IS NULL"))
                .bind(&l.medicine_id)
                .fetch_optional(&mut *tx.tx)
                .await?
                .ok_or_else(|| StoreError::Invalid("A medicine on the bill is not in the list".into()))?;
        let batch_no = l.batch_no.trim().to_uppercase();
        if batch_no.is_empty() {
            return Err(StoreError::Invalid(format!("{name}: give the batch number")));
        }
        let expiry = expiry_day(&l.expiry).ok_or_else(|| StoreError::Invalid(format!("{name}: give the expiry as YYYY-MM")))?;
        if expiry <= today() {
            return Err(StoreError::Invalid(format!("{name}: batch {batch_no} has expired")));
        }
        if l.packs < 0 || l.free_packs < 0 || l.packs + l.free_packs == 0 {
            return Err(StoreError::Invalid(format!("{name}: give how many packs came")));
        }
        if l.cost_per_pack < 0 || l.mrp_per_pack <= 0 {
            return Err(StoreError::Invalid(format!("{name}: give the cost and MRP per pack")));
        }
        if l.cost_per_pack > l.mrp_per_pack {
            return Err(StoreError::Invalid(format!("{name}: the cost is above the MRP")));
        }
        let (mrp, cost) = (l.mrp_per_pack / pack, l.cost_per_pack / pack);
        let existing: Option<String> =
            sqlx::query_scalar(&tx.sql("SELECT id FROM stock_batches WHERE medicine_id = ? AND batch_no = ? AND expiry_date = ? AND deleted_at IS NULL"))
                .bind(&l.medicine_id)
                .bind(&batch_no)
                .bind(&expiry)
                .fetch_optional(&mut *tx.tx)
                .await?;
        let batch_id = match existing {
            Some(b) => {
                update(tx, "stock_batches", &b, &[("mrp", V::N(Some(mrp))), ("purchase_price", V::N(Some(cost))), ("supplier_id", V::T(Some(&r.supplier_id)))])
                    .await?;
                b
            }
            None => {
                let b = new_id();
                insert(
                    tx,
                    "stock_batches",
                    &b,
                    &[
                        ("medicine_id", V::T(Some(&l.medicine_id))),
                        ("batch_no", V::T(Some(&batch_no))),
                        ("expiry_date", V::T(Some(&expiry))),
                        ("mrp", V::N(Some(mrp))),
                        ("purchase_price", V::N(Some(cost))),
                        ("supplier_id", V::T(Some(&r.supplier_id))),
                        ("status", V::T(Some("active"))),
                    ],
                )
                .await?;
                b
            }
        };
        let units = (l.packs + l.free_packs) * pack;
        post(tx, &loc, &batch_id, &l.medicine_id, &[("available", units)], "purchase_receipt", (Some("goods_receipt"), Some(&id)), None, user_id).await?;
        let line_total = l.cost_per_pack * l.packs;
        subtotal += line_total;
        tax_total += line_total * tax / 100;
        items.push((l, batch_id, units, tax, line_total));
    }
    let total = subtotal + tax_total;
    insert(
        tx,
        "goods_receipts",
        &id,
        &[
            ("receipt_no", V::T(Some(&receipt_no))),
            ("clinic_id", V::T(Some(clinic_id))),
            ("location_id", V::T(Some(&loc))),
            ("supplier_id", V::T(Some(&r.supplier_id))),
            ("bill_no", V::T(Some(bill_no))),
            ("bill_date", V::T(Some(&bill_date))),
            ("subtotal", V::N(Some(subtotal))),
            ("tax_total", V::N(Some(tax_total))),
            ("total", V::N(Some(total))),
            ("received_by", V::T(Some(user_id))),
            ("created_at", V::N(Some(now_ms()))),
            ("purchase_order_id", V::T(r.purchase_order_id.as_deref())),
        ],
    )
    .await?;
    if let Some(po) = &r.purchase_order_id {
        let got: Vec<(String, i64)> = r.lines.iter().map(|l| (l.medicine_id.clone(), l.packs)).collect();
        super::purchasing::received(tx, po, &got).await?;
    }
    for (l, batch_id, units, tax, line_total) in items {
        insert(
            tx,
            "goods_receipt_items",
            &new_id(),
            &[
                ("goods_receipt_id", V::T(Some(&id))),
                ("medicine_id", V::T(Some(&l.medicine_id))),
                ("batch_id", V::T(Some(&batch_id))),
                ("packs", V::N(Some(l.packs))),
                ("free_packs", V::N(Some(l.free_packs))),
                ("units", V::N(Some(units))),
                ("cost_per_pack", V::N(Some(l.cost_per_pack))),
                ("mrp_per_pack", V::N(Some(l.mrp_per_pack))),
                ("tax_rate", V::N(Some(tax))),
                ("line_total", V::N(Some(line_total))),
            ],
        )
        .await?;
    }
    ledger(tx, &r.supplier_id, "bill", (Some(&id), Some(bill_no)), total, None, None, &bill_date, user_id).await?;
    Ok(Received { id, receipt_no, subtotal, tax_total, total })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReceiptRow {
    pub id: String,
    pub receipt_no: String,
    pub supplier_name: String,
    pub bill_no: String,
    pub bill_date: String,
    pub total: i64,
    pub lines: i64,
    pub received_by: Option<String>,
    pub created_at: i64,
}

pub async fn receipts(db: &Db, limit: i64) -> Result<Vec<ReceiptRow>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT g.id, g.receipt_no, s.name AS supplier_name, g.bill_no, g.bill_date, g.total, \
         CAST((SELECT COUNT(*) FROM goods_receipt_items i WHERE i.goods_receipt_id = g.id) AS BIGINT) AS lines, u.name AS received_by, g.created_at \
         FROM goods_receipts g JOIN suppliers s ON s.id = g.supplier_id LEFT JOIN users u ON u.id = g.received_by \
         WHERE g.deleted_at IS NULL ORDER BY g.created_at DESC LIMIT ?",
    ))
    .bind(limit)
    .fetch_all(db.pool())
    .await?)
}

// ---------------------------------------------------------------- corrections

#[derive(Debug, Clone, Deserialize)]
pub struct Adjust {
    pub batch_id: String,
    /// damage | quarantine | release | count | write_off | expired
    pub action: String,
    /// Units. For `count`, more (+) or fewer (−) than the shelf shows.
    pub qty: i64,
    pub reason: String,
}

pub async fn adjust(tx: &mut Tx, clinic_id: &str, a: &Adjust, user_id: &str) -> Result<()> {
    let reason = a.reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why".into()));
    }
    if a.qty == 0 || (a.action != "count" && a.qty < 0) {
        return Err(StoreError::Invalid("Give how many units".into()));
    }
    let q = a.qty;
    let (deltas, kind): (Vec<(&str, i64)>, &str) = match a.action.as_str() {
        "damage" => (vec![("available", -q), ("damaged", q)], "adjustment"),
        "quarantine" => (vec![("available", -q), ("quarantine", q)], "adjustment"),
        "release" => (vec![("quarantine", -q), ("available", q)], "adjustment"),
        "count" => (vec![("available", q)], "adjustment"),
        "write_off" => (vec![("damaged", -q)], "adjustment"),
        "expired" => (vec![("available", -q)], "expiry"),
        _ => return Err(StoreError::Invalid("Unknown correction".into())),
    };
    let medicine_id: String = sqlx::query_scalar(&tx.sql("SELECT medicine_id FROM stock_batches WHERE id = ? AND deleted_at IS NULL"))
        .bind(&a.batch_id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
    let loc = counter_location(tx, clinic_id).await?;
    post(tx, &loc, &a.batch_id, &medicine_id, &deltas, kind, (Some(a.action.as_str()), None), Some(reason), user_id).await
}

// ---------------------------------------------------------------- returns to the supplier

#[derive(Debug, Clone, Deserialize)]
pub struct ReturnLine {
    pub batch_id: String,
    /// available | damaged | quarantine
    #[serde(default = "available")]
    pub from: String,
    pub qty: i64,
}
fn available() -> String {
    "available".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReturnIn {
    #[serde(default)]
    pub credit_note_no: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    pub lines: Vec<ReturnLine>,
}

/// Goods sent back: they leave the stock at cost, and the supplier's account goes down by that much (with GST).
pub async fn return_goods(tx: &mut Tx, clinic_id: &str, supplier_id: &str, r: &ReturnIn, user_id: &str) -> Result<i64> {
    supplier_exists(tx, supplier_id).await?;
    if r.lines.is_empty() || r.lines.iter().any(|l| l.qty <= 0) {
        return Err(StoreError::Invalid("Pick the batches and how many units go back".into()));
    }
    let loc = counter_location(tx, clinic_id).await?;
    let id = new_id();
    let mut credit = 0;
    for l in &r.lines {
        if !["available", "damaged", "quarantine"].contains(&l.from.as_str()) {
            return Err(StoreError::Invalid("Return from the shelf, damaged or quarantine".into()));
        }
        let (medicine_id, cost, tax): (String, i64, i64) = sqlx::query_as(&tx.sql(
            "SELECT b.medicine_id, b.purchase_price, m.tax_rate FROM stock_batches b JOIN medicines m ON m.id = b.medicine_id WHERE b.id = ? AND b.deleted_at IS NULL",
        ))
        .bind(&l.batch_id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
        post(
            tx,
            &loc,
            &l.batch_id,
            &medicine_id,
            &[(l.from.as_str(), -l.qty)],
            "purchase_return",
            (Some("supplier_return"), Some(&id)),
            clean(&r.reason),
            user_id,
        )
        .await?;
        let net = cost * l.qty;
        credit += net + net * tax / 100;
    }
    ledger(tx, supplier_id, "return", (Some(&id), clean(&r.credit_note_no)), -credit, None, clean(&r.reason), &today(), user_id).await?;
    Ok(credit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_from_strip() {
        assert_eq!(expiry_day("2027-11").as_deref(), Some("2027-11-30"));
        assert_eq!(expiry_day("2028-02").as_deref(), Some("2028-02-29"));
        assert_eq!(expiry_day("2027-02-14").as_deref(), Some("2027-02-14"));
        assert_eq!(expiry_day("11/2027"), None);
        assert_eq!(expiry_day("2027-13"), None);
    }

    #[test]
    fn oldest_bills_paid_first() {
        // 100 (70 days old) + 50 (10 days old), 120 paid → 30 left on the newer bill.
        let a = age([(10_000, "2026-10-14"), (5_000, "2026-12-13"), (-12_000, "2026-12-20")].into_iter(), "2026-12-23");
        assert_eq!(a, [3_000, 0, 0, 0]);
    }
}
