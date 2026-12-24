//! Purchase orders and reorder suggestions (today's spec §80–81, §86; mock-up pharmacy-returns-orders.html, port
//! step 7e). draft → waiting (above the approval amount) → approved → partly received → received, or cancelled
//! before goods arrive. An order above the amount is approved by someone else with pharmacy.approve_orders.

use super::lab::{V, insert, update};
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::roles::Role;
use clinicflow_domain::{Paise, new_id, numbering};
use serde::{Deserialize, Serialize};

const LIMIT: &str = "pharmacy.po_approval_above";
/// ₹25,000, as today.
const DEFAULT_LIMIT: i64 = 2_500_000;

pub async fn limit(db: &Db) -> Result<i64> {
    let v: Option<String> = sqlx::query_scalar(&db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
        .bind(LIMIT)
        .fetch_optional(db.pool())
        .await?;
    Ok(v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v)).and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_LIMIT))
}

pub async fn set_limit(tx: &mut Tx, paise: i64) -> Result<()> {
    if paise < 0 {
        return Err(StoreError::Invalid("The amount cannot be negative".into()));
    }
    tx.set_setting(LIMIT, &paise.to_string()).await
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Order {
    pub id: String,
    pub order_no: String,
    pub supplier_id: String,
    pub supplier_name: Option<String>,
    pub status: String,
    pub total: i64,
    pub notes: Option<String>,
    pub created_by: String,
    pub created_by_name: Option<String>,
    pub created_at: i64,
    pub approved_by_name: Option<String>,
    pub approved_at: Option<i64>,
    pub cancel_reason: Option<String>,
}

const ORDER: &str = "SELECT o.id, o.order_no, o.supplier_id, s.name AS supplier_name, o.status, o.total, o.notes, o.created_by, cu.name AS created_by_name, \
     o.created_at, au.name AS approved_by_name, o.approved_at, o.cancel_reason FROM purchase_orders o LEFT JOIN suppliers s ON s.id = o.supplier_id \
     LEFT JOIN users cu ON cu.id = o.created_by LEFT JOIN users au ON au.id = o.approved_by WHERE o.deleted_at IS NULL";

/// Open orders first (draft, waiting, approved, partly received), then the latest 100 closed ones.
pub async fn orders(db: &Db) -> Result<Vec<Order>> {
    let mut v: Vec<Order> =
        sqlx::query_as(&db.sql(&format!("{ORDER} AND o.status IN ('draft', 'waiting', 'approved', 'partly_received') ORDER BY o.created_at DESC")))
            .fetch_all(db.pool())
            .await?;
    let closed: Vec<Order> = sqlx::query_as(&db.sql(&format!("{ORDER} AND o.status IN ('received', 'cancelled') ORDER BY o.created_at DESC LIMIT 100")))
        .fetch_all(db.pool())
        .await?;
    v.extend(closed);
    Ok(v)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct OrderItem {
    pub id: String,
    pub medicine_id: String,
    pub name: String,
    pub pack_size: i64,
    pub packs: i64,
    pub received_packs: i64,
    pub cost_per_pack: i64,
    pub tax_rate: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderDetail {
    #[serde(flatten)]
    pub order: Order,
    pub items: Vec<OrderItem>,
    pub approval_above: i64,
}

pub async fn order(db: &Db, id: &str) -> Result<OrderDetail> {
    let order: Order = sqlx::query_as(&db.sql(&format!("{ORDER} AND o.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    let items = sqlx::query_as(&db.sql(
        "SELECT i.id, i.medicine_id, m.name, m.pack_size, i.packs, i.received_packs, i.cost_per_pack, i.tax_rate FROM purchase_order_items i \
         JOIN medicines m ON m.id = i.medicine_id WHERE i.order_id = ? AND i.deleted_at IS NULL ORDER BY m.name",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    Ok(OrderDetail { order, items, approval_above: limit(db).await? })
}

#[derive(Debug, Clone, Deserialize)]
pub struct OrderLine {
    pub medicine_id: String,
    pub packs: i64,
    /// Paise, before GST.
    pub cost_per_pack: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OrderIn {
    pub supplier_id: String,
    pub lines: Vec<OrderLine>,
    #[serde(default)]
    pub notes: Option<String>,
}

async fn status_of(tx: &mut Tx, id: &str) -> Result<(String, String, i64)> {
    sqlx::query_as(&tx.sql("SELECT status, created_by, total FROM purchase_orders WHERE id = ? AND deleted_at IS NULL"))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)
}

/// Make (`id` None) or change a draft order. Its lines are replaced.
pub async fn save(tx: &mut Tx, id: Option<&str>, clinic_id: &str, o: &OrderIn, user_id: &str) -> Result<String> {
    let supplier: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM suppliers WHERE id = ? AND deleted_at IS NULL"))
        .bind(&o.supplier_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if supplier == 0 {
        return Err(StoreError::Invalid("Pick the supplier".into()));
    }
    if o.lines.is_empty() {
        return Err(StoreError::Invalid("Add the medicines to order".into()));
    }
    let mut total = 0;
    let mut lines = Vec::new();
    for l in &o.lines {
        let (name, tax): (String, i64) = sqlx::query_as(&tx.sql("SELECT name, tax_rate FROM medicines WHERE id = ? AND deleted_at IS NULL"))
            .bind(&l.medicine_id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or_else(|| StoreError::Invalid("A medicine on the order is not in the list".into()))?;
        if l.packs < 1 {
            return Err(StoreError::Invalid(format!("{name}: give how many packs")));
        }
        if l.cost_per_pack < 0 {
            return Err(StoreError::Invalid(format!("{name}: give the cost per pack")));
        }
        let line = l.packs * l.cost_per_pack;
        total += line + line * tax / 100;
        lines.push((l, tax));
    }
    let notes = o.notes.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let id = match id {
        Some(id) => {
            let (status, ..) = status_of(tx, id).await?;
            if status != "draft" {
                return Err(StoreError::Conflict("Only a draft order can be changed".into()));
            }
            update(tx, "purchase_orders", id, &[("supplier_id", V::T(Some(&o.supplier_id))), ("total", V::N(Some(total))), ("notes", V::T(notes))]).await?;
            let old: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM purchase_order_items WHERE order_id = ? AND deleted_at IS NULL"))
                .bind(id)
                .fetch_all(&mut *tx.tx)
                .await?;
            for i in old {
                update(tx, "purchase_order_items", &i, &[("deleted_at", V::N(Some(now_ms())))]).await?;
            }
            id.to_owned()
        }
        None => {
            let id = new_id();
            let order_no = tx.issue_number(numbering::PURCHASE_ORDER, clinic_id).await?;
            insert(
                tx,
                "purchase_orders",
                &id,
                &[
                    ("order_no", V::T(Some(&order_no))),
                    ("clinic_id", V::T(Some(clinic_id))),
                    ("supplier_id", V::T(Some(&o.supplier_id))),
                    ("status", V::T(Some("draft"))),
                    ("total", V::N(Some(total))),
                    ("notes", V::T(notes)),
                    ("created_by", V::T(Some(user_id))),
                    ("created_at", V::N(Some(now_ms()))),
                ],
            )
            .await?;
            id
        }
    };
    for (l, tax) in lines {
        insert(
            tx,
            "purchase_order_items",
            &new_id(),
            &[
                ("order_id", V::T(Some(&id))),
                ("medicine_id", V::T(Some(&l.medicine_id))),
                ("packs", V::N(Some(l.packs))),
                ("received_packs", V::N(Some(0))),
                ("cost_per_pack", V::N(Some(l.cost_per_pack))),
                ("tax_rate", V::N(Some(tax))),
            ],
        )
        .await?;
    }
    Ok(id)
}

/// Send a draft on: approved at once up to the approval amount, otherwise it waits for an approver.
pub async fn submit(tx: &mut Tx, id: &str, user_id: &str) -> Result<String> {
    let (status, _, total) = status_of(tx, id).await?;
    if status != "draft" {
        return Err(StoreError::Conflict("This order was already sent on".into()));
    }
    let above = tx.setting(LIMIT).await?.and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_LIMIT);
    if total > above {
        update(tx, "purchase_orders", id, &[("status", V::T(Some("waiting")))]).await?;
        let (no, clinic): (String, String) =
            sqlx::query_as(&tx.sql("SELECT order_no, clinic_id FROM purchase_orders WHERE id = ?")).bind(id).fetch_one(&mut *tx.tx).await?;
        notifications::notify(
            tx,
            New {
                to: To::Role(Role::PharmacyManager),
                clinic_id: Some(&clinic),
                kind: "pharmacy.order_approval",
                title: "Purchase order to approve".into(),
                body: format!("{no}: {}", Paise(total)),
                action_url: Some("/stock".into()),
                urgent: false,
            },
        )
        .await?;
        Ok("waiting".into())
    } else {
        update(tx, "purchase_orders", id, &[("status", V::T(Some("approved"))), ("approved_by", V::T(Some(user_id))), ("approved_at", V::N(Some(now_ms())))])
            .await?;
        Ok("approved".into())
    }
}

/// Approve a waiting order: never one's own (administrators excepted).
pub async fn approve(tx: &mut Tx, id: &str, user_id: &str, is_admin: bool) -> Result<()> {
    let (status, created_by, _) = status_of(tx, id).await?;
    if status != "waiting" {
        return Err(StoreError::Conflict("This order is not waiting for approval".into()));
    }
    if created_by == user_id && !is_admin {
        return Err(StoreError::Conflict("Someone else must approve your own order".into()));
    }
    update(tx, "purchase_orders", id, &[("status", V::T(Some("approved"))), ("approved_by", V::T(Some(user_id))), ("approved_at", V::N(Some(now_ms())))]).await
}

/// Cancel before any goods came.
pub async fn cancel(tx: &mut Tx, id: &str, reason: &str) -> Result<()> {
    let (status, ..) = status_of(tx, id).await?;
    if !matches!(status.as_str(), "draft" | "waiting" | "approved") {
        return Err(StoreError::Conflict("Goods already came against this order".into()));
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the order is cancelled".into()));
    }
    update(tx, "purchase_orders", id, &[("status", V::T(Some("cancelled"))), ("cancel_reason", V::T(Some(reason)))]).await
}

/// Goods may come against an approved (or partly received) order from its own supplier.
pub(crate) async fn check_receivable(tx: &mut Tx, id: &str, supplier_id: &str) -> Result<()> {
    let row: Option<(String, String)> = sqlx::query_as(&tx.sql("SELECT status, supplier_id FROM purchase_orders WHERE id = ? AND deleted_at IS NULL"))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let (status, supplier) = row.ok_or_else(|| StoreError::Invalid("Unknown purchase order".into()))?;
    if supplier != supplier_id {
        return Err(StoreError::Invalid("That order is with another supplier".into()));
    }
    if status != "approved" && status != "partly_received" {
        return Err(StoreError::Conflict("Goods can only come against an approved order".into()));
    }
    Ok(())
}

/// Move an order's received packs on after a goods receipt.
pub(crate) async fn received(tx: &mut Tx, id: &str, got: &[(String, i64)]) -> Result<()> {
    for (medicine, packs) in got {
        let item: Option<(String, i64)> =
            sqlx::query_as(&tx.sql("SELECT id, received_packs FROM purchase_order_items WHERE order_id = ? AND medicine_id = ? AND deleted_at IS NULL"))
                .bind(id)
                .bind(medicine)
                .fetch_optional(&mut *tx.tx)
                .await?;
        if let Some((item, done)) = item {
            update(tx, "purchase_order_items", &item, &[("received_packs", V::N(Some(done + packs)))]).await?;
        }
    }
    let open: i64 = sqlx::query_scalar(
        &tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM purchase_order_items WHERE order_id = ? AND received_packs < packs AND deleted_at IS NULL"),
    )
    .bind(id)
    .fetch_one(&mut *tx.tx)
    .await?;
    update(tx, "purchase_orders", id, &[("status", V::T(Some(if open == 0 { "received" } else { "partly_received" })))]).await
}

// ---------------------------------------------------------------- reorder suggestions

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub medicine_id: String,
    pub name: String,
    pub pack_size: i64,
    pub on_shelf: i64,
    pub on_order: i64,
    pub reorder_level: i64,
    pub suggested_packs: i64,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub cost_per_pack: Option<i64>,
}

/// Who a medicine last came from (id, name) and its cost per pack then.
pub(crate) async fn last_supplier(db: &Db, medicine_id: &str) -> Result<Option<(Option<String>, Option<String>, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT r.supplier_id, s.name, gi.cost_per_pack FROM goods_receipt_items gi JOIN goods_receipts r ON r.id = gi.goods_receipt_id \
         LEFT JOIN suppliers s ON s.id = r.supplier_id WHERE gi.medicine_id = ? ORDER BY r.created_at DESC LIMIT 1",
    ))
    .bind(medicine_id)
    .fetch_optional(db.pool())
    .await?)
}

/// Medicines at or under their reorder level: what is on the shelf and on order, and how many packs to order
/// (the reorder quantity, or enough to reach twice the level), from the supplier they last came from.
pub async fn suggestions(db: &Db) -> Result<Vec<Suggestion>> {
    type Row = (String, String, i64, i64, i64, i64, i64);
    let day = today();
    let rows: Vec<Row> = sqlx::query_as(&db.sql(
        "SELECT m.id, m.name, m.pack_size, m.reorder_level, m.reorder_quantity, \
         CAST(COALESCE((SELECT SUM(s.qty_available) FROM stock s JOIN stock_batches b ON b.id = s.batch_id WHERE s.medicine_id = m.id AND s.deleted_at IS NULL AND b.status = 'active' AND b.expiry_date > ?), 0) AS BIGINT), \
         CAST(COALESCE((SELECT SUM((i.packs - i.received_packs) * m.pack_size) FROM purchase_order_items i JOIN purchase_orders o ON o.id = i.order_id \
            WHERE i.medicine_id = m.id AND i.deleted_at IS NULL AND o.status IN ('draft', 'waiting', 'approved', 'partly_received') AND i.packs > i.received_packs), 0) \
            + COALESCE((SELECT SUM(b.sent) FROM stock_transfer_batches b JOIN stock_transfers t ON t.id = b.transfer_id WHERE b.medicine_id = m.id AND t.status = 'sent' AND b.deleted_at IS NULL), 0) AS BIGINT) \
         FROM medicines m WHERE m.is_active = 1 AND m.deleted_at IS NULL AND m.reorder_level > 0 ORDER BY m.name",
    ))
    .bind(&day)
    .fetch_all(db.pool())
    .await?;
    let mut v = Vec::new();
    for (id, name, pack, level, reorder_qty, on_shelf, on_order) in rows {
        // Low, and not enough already coming.
        if on_shelf > level || on_shelf + on_order > level {
            continue;
        }
        let want = reorder_qty.max(2 * level - on_shelf - on_order);
        if want <= 0 {
            continue;
        }
        let last = last_supplier(db, &id).await?;
        let (supplier_id, supplier_name, cost) = match last {
            Some((s, n, c)) => (s, n, Some(c)),
            None => (None, None, None),
        };
        v.push(Suggestion {
            medicine_id: id,
            name,
            pack_size: pack,
            on_shelf,
            on_order,
            reorder_level: level,
            suggested_packs: (want + pack - 1) / pack.max(1),
            supplier_id,
            supplier_name,
            cost_per_pack: cost,
        });
    }
    Ok(v)
}
