//! Medicines kept aside for a waiting prescription (today's `stock_reservations`): the units leave the shelf count for
//! two hours, so nobody else sells them. Selling the prescription uses them; otherwise they go back by themselves.

use super::lab::{V, insert, update};
use super::stock;
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::new_id;
use clinicflow_domain::pharmacy::{Batch, fefo};

pub const HOLD_MS: i64 = 120 * 60_000;

/// What is kept for one medicine of an order, with the batch that would be given first.
#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct Held {
    pub medicine_id: String,
    pub quantity: i64,
    pub batch_no: String,
    pub expiry_date: String,
    pub mrp: i64,
    pub expires_at: i64,
}

pub(crate) async fn held(db: &Db, order_id: &str) -> Result<Vec<Held>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT r.medicine_id, r.quantity, b.batch_no, b.expiry_date, b.mrp, r.expires_at FROM stock_reservations r JOIN stock_batches b ON b.id = r.batch_id \
         WHERE r.pharmacy_order_id = ? AND r.status = 'active' AND r.deleted_at IS NULL ORDER BY b.expiry_date, b.batch_no",
    ))
    .bind(order_id)
    .fetch_all(db.pool())
    .await?)
}

/// Move an order from one status to another; `false` when it was not in the first.
async fn step(tx: &mut Tx, order_id: &str, clinic_id: Option<&str>, from: &str, to: &str) -> Result<bool> {
    let q = tx.sql(
        "UPDATE pharmacy_orders SET status = ?, version = version + 1, updated_at = ?, updated_by_device = ? \
         WHERE id = ? AND status = ? AND (? IS NULL OR clinic_id = ?) AND deleted_at IS NULL RETURNING id",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    let id: Option<String> =
        sqlx::query_scalar(&q).bind(to).bind(hlc).bind(dev).bind(order_id).bind(from).bind(clinic_id).bind(clinic_id).fetch_optional(&mut *tx.tx).await?;
    if id.is_some() {
        tx.log("pharmacy_orders", order_id, "update", &serde_json::json!({"status": to})).await?;
    }
    Ok(id.is_some())
}

/// Keep a waiting prescription's medicines aside, first expiry first. What is short is kept as far as it goes.
pub async fn reserve(tx: &mut Tx, clinic_id: &str, order_id: &str, user_id: &str) -> Result<i64> {
    if !step(tx, order_id, Some(clinic_id), "pending", "reserved").await? {
        return Err(StoreError::Conflict("This prescription is already kept aside or given".into()));
    }
    let location = super::pharmacy::counter_location(tx, clinic_id).await?;
    let items: Vec<(String, i64)> = sqlx::query_as(&tx.sql(
        "SELECT medicine_id, quantity FROM pharmacy_order_items WHERE pharmacy_order_id = ? AND medicine_id IS NOT NULL AND quantity > 0 AND deleted_at IS NULL ORDER BY id",
    ))
    .bind(order_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let (now, day) = (now_ms(), today());
    let mut kept = 0;
    for (medicine, want) in items {
        let rows: Vec<(String, String, String, i64)> = sqlx::query_as(&tx.sql(
            "SELECT b.id, b.batch_no, b.expiry_date, s.qty_available FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
             WHERE s.location_id = ? AND s.medicine_id = ? AND s.qty_available > 0 AND b.status = 'active' AND b.expiry_date > ? AND s.deleted_at IS NULL",
        ))
        .bind(&location)
        .bind(&medicine)
        .bind(&day)
        .fetch_all(&mut *tx.tx)
        .await?;
        let batches: Vec<Batch> = rows.into_iter().map(|(id, batch_no, expiry, on_hand)| Batch { id, batch_no, expiry, on_hand }).collect();
        let take = want.min(batches.iter().map(|b| b.on_hand).sum());
        if take == 0 {
            continue;
        }
        for p in fefo(&batches, take, &day).map_err(|e| StoreError::Conflict(e.to_string()))? {
            let moves = [("available", -p.qty), ("reserved", p.qty)];
            stock::post(tx, &location, &p.batch_id, &medicine, &moves, "reserve", (Some("pharmacy_order"), Some(order_id)), None, user_id).await?;
            let device = tx.device();
            insert(
                tx,
                "stock_reservations",
                &new_id(),
                &[
                    ("pharmacy_order_id", V::T(Some(order_id))),
                    ("location_id", V::T(Some(&location))),
                    ("batch_id", V::T(Some(&p.batch_id))),
                    ("medicine_id", V::T(Some(&medicine))),
                    ("quantity", V::N(Some(p.qty))),
                    ("status", V::T(Some("active"))),
                    ("expires_at", V::N(Some(now + HOLD_MS))),
                    ("held_by_device", V::T(Some(&device))),
                    ("created_by", V::T(Some(user_id))),
                    ("created_at", V::N(Some(now))),
                ],
            )
            .await?;
            kept += p.qty;
        }
    }
    if kept == 0 {
        return Err(StoreError::Conflict("None of these medicines are in stock".into()));
    }
    Ok(kept)
}

/// Put an order's kept units back on the shelf and close its reservations as `released` or `consumed`. A sale does
/// this first, in its own transaction, then sells from the shelf as usual.
pub(crate) async fn put_back(tx: &mut Tx, order_id: &str, status: &str, user_id: &str) -> Result<i64> {
    let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(&tx.sql(
        "SELECT id, location_id, batch_id, medicine_id, quantity FROM stock_reservations WHERE pharmacy_order_id = ? AND status = 'active' AND deleted_at IS NULL",
    ))
    .bind(order_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let mut back = 0;
    for (id, location, batch, medicine, qty) in rows {
        // Guarded, so two people (or a person and the clock) never put the same units back twice.
        let mine: Option<String> = sqlx::query_scalar(&tx.sql("UPDATE stock_reservations SET status = ? WHERE id = ? AND status = 'active' RETURNING id"))
            .bind(status)
            .bind(&id)
            .fetch_optional(&mut *tx.tx)
            .await?;
        if mine.is_none() {
            continue;
        }
        update(tx, "stock_reservations", &id, &[("status", V::T(Some(status)))]).await?;
        let moves = [("reserved", -qty), ("available", qty)];
        stock::post(tx, &location, &batch, &medicine, &moves, "release", (Some("pharmacy_order"), Some(order_id)), None, user_id).await?;
        back += qty;
    }
    Ok(back)
}

/// The pharmacist puts the medicines back; the prescription waits again.
pub async fn release(tx: &mut Tx, clinic_id: &str, order_id: &str, user_id: &str) -> Result<()> {
    if !step(tx, order_id, Some(clinic_id), "reserved", "pending").await? {
        return Err(StoreError::Conflict("Nothing is kept aside for this prescription".into()));
    }
    put_back(tx, order_id, "released", user_id).await?;
    Ok(())
}

/// Put back what this device kept aside and nobody collected in time. Returns how many orders.
pub async fn release_expired(db: &Db, now: i64) -> Result<usize> {
    let due: Vec<(String, String)> = sqlx::query_as(&db.sql(
        "SELECT pharmacy_order_id, MIN(created_by) FROM stock_reservations WHERE status = 'active' AND expires_at <= ? AND held_by_device = ? AND deleted_at IS NULL \
         GROUP BY pharmacy_order_id",
    ))
    .bind(now)
    .bind(db.device_id())
    .fetch_all(db.pool())
    .await?;
    for (order, user) in &due {
        let mut tx = db.begin().await?;
        step(&mut tx, order, None, "reserved", "pending").await?;
        put_back(&mut tx, order, "released", user).await?;
        tx.commit().await?;
    }
    Ok(due.len())
}
