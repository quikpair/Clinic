//! Low stock and expiry (today's spec §85–86, port step 7g). A medicine that a sale or a transfer takes down to its
//! reorder level is told once, when it happens. Each morning one notice sums up what expired on the shelf, what
//! expires in 30, 60 or 90 days, and what is running low. Expired batches are never sold: every pick skips them.

use super::central::LEVEL;
use super::notifications::notify_clinic;
use super::reminders::local;
use crate::{Db, Result, Tx, day_of, today};
use clinicflow_domain::roles::Role;

const DAY: i64 = 24 * 3_600_000;
const KEEPERS: [Role; 3] = [Role::Pharmacist, Role::PharmacyManager, Role::InventoryManager];
const MORNING: &str = "pharmacy.stock_today";

/// Call after `taken` units left the shelf: tells the clinic when that took the medicine down to its reorder level.
pub(crate) async fn went_low(tx: &mut Tx, clinic_id: &str, location_id: &str, medicine_id: &str, taken: i64) -> Result<()> {
    let (name, level, left): (String, i64, i64) = sqlx::query_as(&tx.sql(&format!(
        "SELECT m.name, {LEVEL}, CAST(COALESCE((SELECT SUM(s.qty_available) FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
         WHERE s.medicine_id = m.id AND s.location_id = ? AND s.deleted_at IS NULL AND b.status = 'active' AND b.expiry_date > ?), 0) AS BIGINT) \
         FROM medicines m WHERE m.id = ?",
    )))
    .bind(clinic_id)
    .bind(location_id)
    .bind(today())
    .bind(medicine_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    if level < 1 || left > level || left + taken <= level {
        return Ok(());
    }
    let title = if left < 1 { format!("{name} is finished") } else { format!("{name} is running low") };
    let body = format!("{} left on the shelf, reorder at {level}", left.max(0));
    notify_clinic(tx, &KEEPERS, clinic_id, None, "pharmacy.low_stock", &title, &body, "/stock").await
}

fn batches(n: i64) -> String {
    format!("{n} batch{}", if n == 1 { "" } else { "es" })
}

/// The morning notice, once a day per clinic between 08:00 and 10:00 clinic time: when a batch on the shelf has
/// expired or reaches 30, 60 or 90 days, and every Monday when something is low. Returns how many clinics were told.
pub async fn morning(db: &Db, now: i64) -> Result<usize> {
    if !("08:00".."10:00").contains(&&local(now)[11..16]) {
        return Ok(0);
    }
    let day = day_of(now);
    let monday = ((now + 19_800_000).div_euclid(DAY) + 3).rem_euclid(7) == 0;
    let shelves: Vec<(String, String)> = sqlx::query_as(
        "SELECT w.clinic_id, l.id FROM inventory_locations l JOIN warehouses w ON w.id = l.warehouse_id \
         WHERE w.clinic_id IS NOT NULL AND l.is_sellable = 1 AND l.is_active = 1 AND l.is_default = 1 AND l.deleted_at IS NULL ORDER BY w.clinic_id",
    )
    .fetch_all(db.pool())
    .await?;
    let mut told = 0;
    for (clinic, shelf) in shelves {
        let mut tx = db.begin().await?;
        let done: i64 =
            sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM app_notifications WHERE type = ? AND clinic_id = ? AND created_at >= ?"))
                .bind(MORNING)
                .bind(&clinic)
                .bind(crate::day_ms(&day))
                .fetch_one(&mut *tx.tx)
                .await?;
        if done > 0 {
            continue;
        }
        let on_shelf = "SELECT CAST(COUNT(*) AS BIGINT) FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
             WHERE s.location_id = ? AND s.qty_available > 0 AND s.deleted_at IS NULL AND b.status = 'active' AND b.expiry_date";
        let expired: i64 = sqlx::query_scalar(&tx.sql(&format!("{on_shelf} <= ?"))).bind(&shelf).bind(&day).fetch_one(&mut *tx.tx).await?;
        let mut parts = vec![];
        if expired > 0 {
            parts.push(format!("{} expired: take {} off the shelf", batches(expired), if expired == 1 { "it" } else { "them" }));
        }
        for days in [30, 60, 90] {
            let n: i64 = sqlx::query_scalar(&tx.sql(&format!("{on_shelf} = ?"))).bind(&shelf).bind(day_of(now + days * DAY)).fetch_one(&mut *tx.tx).await?;
            if n > 0 {
                parts.push(format!("{} expire{} in {days} days", batches(n), if n == 1 { "s" } else { "" }));
            }
        }
        if !parts.is_empty() || monday {
            let low: i64 = sqlx::query_scalar(&tx.sql(&format!(
                "SELECT CAST(COUNT(*) AS BIGINT) FROM medicines m WHERE m.is_active = 1 AND m.deleted_at IS NULL AND {LEVEL} > 0 \
                 AND {LEVEL} >= COALESCE((SELECT SUM(s.qty_available) FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
                 WHERE s.medicine_id = m.id AND s.location_id = ? AND s.deleted_at IS NULL AND b.status = 'active' AND b.expiry_date > ?), 0)",
            )))
            .bind(&clinic)
            .bind(&clinic)
            .bind(&shelf)
            .bind(&day)
            .fetch_one(&mut *tx.tx)
            .await?;
            if low > 0 {
                parts.push(format!("{low} medicine{} running low", if low == 1 { "" } else { "s" }));
            }
        }
        if !parts.is_empty() {
            notify_clinic(&mut tx, &KEEPERS, &clinic, None, MORNING, "Pharmacy stock today", &parts.join(" · "), "/stock").await?;
            tx.commit().await?;
            told += 1;
        }
    }
    Ok(told)
}
