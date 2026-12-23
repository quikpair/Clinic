//! Counter sale returns (today's spec §97; mock-up pharmacy-returns-orders.html, port step 7e). Each return is its
//! own document: medicines go back on the shelf or are set aside as damaged, the bill gets negative "Returned"
//! lines, and the money comes off what was still owed first, the rest given back against the bill's payment.

use super::bills::{self, RefundIn};
use super::lab::{V, insert, update};
use super::stock;
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::billing::Method;
use clinicflow_domain::{new_id, numbering};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SaleRow {
    pub id: String,
    pub sale_no: String,
    pub invoice_id: Option<String>,
    pub invoice_no: Option<String>,
    pub patient_name: Option<String>,
    pub total: i64,
    pub returned: i64,
    pub created_at: i64,
}

const ROW: &str = "SELECT s.id, s.sale_no, s.invoice_id, i.invoice_no, \
     NULLIF(TRIM(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')), '') AS patient_name, s.total, \
     CAST(COALESCE((SELECT SUM(r.total) FROM sale_returns r WHERE r.sale_id = s.id AND r.deleted_at IS NULL), 0) AS BIGINT) AS returned, s.created_at \
     FROM sales s LEFT JOIN invoices i ON i.id = s.invoice_id LEFT JOIN patients p ON p.id = s.patient_id WHERE s.deleted_at IS NULL";

/// Recent sales (the last 30 days), or ones matching a sale or bill number, MRN or name.
pub async fn sales(db: &Db, q: &str) -> Result<Vec<SaleRow>> {
    let q = q.trim().to_lowercase();
    let since = now_ms() - 30 * 86_400_000;
    let mut sql = format!("{ROW} AND s.created_at >= ?");
    if !q.is_empty() {
        sql.push_str(
            " AND (LOWER(s.sale_no) LIKE ? OR LOWER(COALESCE(i.invoice_no, '')) LIKE ? OR LOWER(COALESCE(p.mrn, '')) LIKE ? \
             OR LOWER(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')) LIKE ?)",
        );
    }
    sql.push_str(" ORDER BY s.created_at DESC LIMIT 100");
    let sql = db.sql(&sql);
    let mut query = sqlx::query_as(&sql).bind(since);
    let like = format!("%{q}%");
    if !q.is_empty() {
        query = query.bind(like.clone()).bind(like.clone()).bind(like.clone()).bind(like);
    }
    Ok(query.fetch_all(db.pool()).await?)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SaleItem {
    pub id: String,
    pub medicine_id: String,
    pub name: String,
    pub batch_no: String,
    pub quantity: i64,
    pub returned_quantity: i64,
    pub unit_price: i64,
    pub line_total: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReturnRow {
    pub return_no: String,
    pub total: i64,
    pub off_due: i64,
    pub refunded: i64,
    pub reason: String,
    pub returned_by_name: Option<String>,
    pub returned_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaleDetail {
    #[serde(flatten)]
    pub sale: SaleRow,
    pub items: Vec<SaleItem>,
    pub returns: Vec<ReturnRow>,
}

pub async fn sale(db: &Db, id: &str) -> Result<SaleDetail> {
    let sale: SaleRow = sqlx::query_as(&db.sql(&format!("{ROW} AND s.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    let items = sqlx::query_as(&db.sql(
        "SELECT si.id, si.medicine_id, m.name, b.batch_no, si.quantity, si.returned_quantity, si.unit_price, si.line_total \
         FROM sale_items si JOIN medicines m ON m.id = si.medicine_id JOIN stock_batches b ON b.id = si.batch_id WHERE si.sale_id = ? AND si.deleted_at IS NULL",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let returns = sqlx::query_as(&db.sql(
        "SELECT r.return_no, r.total, r.off_due, r.refunded, r.reason, u.name AS returned_by_name, r.returned_at FROM sale_returns r \
         LEFT JOIN users u ON u.id = r.returned_by WHERE r.sale_id = ? AND r.deleted_at IS NULL ORDER BY r.returned_at",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    Ok(SaleDetail { sale, items, returns })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReturnLine {
    pub sale_item_id: String,
    pub quantity: i64,
    /// Back on the shelf (default) or set aside as damaged.
    #[serde(default = "yes")]
    pub to_shelf: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReturnIn {
    pub lines: Vec<ReturnLine>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Returned {
    pub return_no: String,
    pub total: i64,
    pub off_due: i64,
    pub refunded: i64,
    pub refund_no: Option<String>,
}

/// GST carved out of a price that includes it.
fn tax_in(amount: i64, rate: i64) -> i64 {
    if rate <= 0 {
        return 0;
    }
    ((amount as i128 * rate as i128 * 2 + (100 + rate) as i128) / (2 * (100 + rate) as i128)) as i64
}

pub async fn return_sale(tx: &mut Tx, sale_id: &str, r: &ReturnIn, user_id: &str) -> Result<Returned> {
    let reason = r.reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the medicines came back".into()));
    }
    let lines: Vec<&ReturnLine> = r.lines.iter().filter(|l| l.quantity != 0).collect();
    if lines.is_empty() {
        return Err(StoreError::Invalid("Give how many of each medicine came back".into()));
    }
    let (clinic_id, location_id, invoice_id, sale_no): (String, String, Option<String>, String) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, location_id, invoice_id, sale_no FROM sales WHERE id = ? AND deleted_at IS NULL"))
            .bind(sale_id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or(StoreError::NotFound)?;
    let invoice_id = invoice_id.ok_or_else(|| StoreError::Invalid("This sale has no bill".into()))?;
    let return_no = tx.issue_number(numbering::SALE_RETURN, &clinic_id).await?;
    let return_id = new_id();
    let mut total = 0;
    let mut tax_total = 0;
    let mut items = Vec::new();
    for l in lines {
        type Item = (String, String, String, i64, i64, i64, i64, String);
        let row: Option<Item> = sqlx::query_as(&tx.sql(
            "SELECT si.medicine_id, si.batch_id, m.name, si.quantity, si.returned_quantity, si.line_total, si.tax_rate, b.batch_no \
             FROM sale_items si JOIN medicines m ON m.id = si.medicine_id JOIN stock_batches b ON b.id = si.batch_id WHERE si.id = ? AND si.sale_id = ?",
        ))
        .bind(&l.sale_item_id)
        .bind(sale_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (medicine_id, batch_id, name, sold, back, line_total, rate, batch_no) =
            row.ok_or_else(|| StoreError::Invalid("That medicine is not on this sale".into()))?;
        if l.quantity < 0 || l.quantity > sold - back {
            return Err(StoreError::Invalid(format!("Only {} of {name} can come back", sold - back)));
        }
        // The part of the line's total (after discount, GST included) for these units; the last units take the rest.
        let amount = if back + l.quantity == sold {
            let before = (line_total as i128 * back as i128 / sold as i128) as i64;
            line_total - before
        } else {
            let upto = (line_total as i128 * (back + l.quantity) as i128 / sold as i128) as i64;
            upto - (line_total as i128 * back as i128 / sold as i128) as i64
        };
        update(tx, "sale_items", &l.sale_item_id, &[("returned_quantity", V::N(Some(back + l.quantity)))]).await?;
        let bucket = if l.to_shelf { "available" } else { "damaged" };
        stock::post(
            tx,
            &location_id,
            &batch_id,
            &medicine_id,
            &[(bucket, l.quantity)],
            "sale_return",
            (Some("sale_return"), Some(&return_id)),
            Some(reason),
            user_id,
        )
        .await?;
        insert(
            tx,
            "sale_return_items",
            &new_id(),
            &[
                ("return_id", V::T(Some(&return_id))),
                ("sale_item_id", V::T(Some(&l.sale_item_id))),
                ("medicine_id", V::T(Some(&medicine_id))),
                ("batch_id", V::T(Some(&batch_id))),
                ("quantity", V::N(Some(l.quantity))),
                ("to_shelf", V::N(Some(i64::from(l.to_shelf)))),
                ("amount", V::N(Some(amount))),
            ],
        )
        .await?;
        let tax = tax_in(amount, rate);
        total += amount;
        tax_total += tax;
        items.push((medicine_id, batch_id, format!("Returned: {name} (batch {batch_no})"), l.quantity, amount, rate, tax));
    }
    // Everything back: the whole remaining bill (any round-off too).
    let left: i64 = sqlx::query_scalar(
        &tx.sql("SELECT CAST(COALESCE(SUM(quantity - returned_quantity), 0) AS BIGINT) FROM sale_items WHERE sale_id = ? AND deleted_at IS NULL"),
    )
    .bind(sale_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    let (inv_total, subtotal, inv_tax, balance, paid, refunded): (i64, i64, i64, i64, i64, i64) =
        sqlx::query_as(&tx.sql("SELECT total, subtotal, tax_total, balance, amount_paid, amount_refunded FROM invoices WHERE id = ?"))
            .bind(&invoice_id)
            .fetch_one(&mut *tx.tx)
            .await?;
    if left == 0 {
        total = inv_total;
    }
    let sort: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COALESCE(MAX(sort), 0) AS BIGINT) FROM invoice_items WHERE invoice_id = ?"))
        .bind(&invoice_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    for (n, (medicine_id, batch_id, label, qty, amount, rate, tax)) in items.iter().enumerate() {
        insert(
            tx,
            "invoice_items",
            &new_id(),
            &[
                ("invoice_id", V::T(Some(&invoice_id))),
                ("medicine_id", V::T(Some(medicine_id))),
                ("batch_id", V::T(Some(batch_id))),
                ("description", V::T(Some(label))),
                ("quantity", V::N(Some(-qty))),
                ("unit_price", V::N(Some(amount / qty))),
                ("price_includes_tax", V::N(Some(1))),
                ("discount", V::N(Some(0))),
                ("tax_rate", V::N(Some(*rate))),
                ("tax_amount", V::N(Some(-tax))),
                ("total", V::N(Some(-amount))),
                ("sort", V::N(Some(sort + 1 + n as i64))),
            ],
        )
        .await?;
    }
    // Off what is still owed first; the rest is given back.
    let off_due = total.min(balance.max(0));
    let give_back = (total - off_due).min(paid - refunded);
    update(
        tx,
        "invoices",
        &invoice_id,
        &[
            ("total", V::N(Some(inv_total - total))),
            ("subtotal", V::N(Some(subtotal - (total - tax_total)))),
            ("tax_total", V::N(Some(inv_tax - tax_total))),
            ("balance", V::N(Some(balance - off_due))),
        ],
    )
    .await?;
    let mut refund_no = None;
    let mut refund_id: Option<String> = None;
    if give_back > 0 {
        let method: String = sqlx::query_scalar(&tx.sql(
            "SELECT p.method_code FROM payment_allocations pa JOIN payments p ON p.id = pa.payment_id WHERE pa.invoice_id = ? ORDER BY p.paid_at DESC LIMIT 1",
        ))
        .bind(&invoice_id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .unwrap_or_else(|| "cash".into());
        let method: Method = serde_json::from_value(serde_json::Value::String(method)).unwrap_or(Method::Cash);
        let r = bills::refund_bill(
            tx,
            &invoice_id,
            &RefundIn { amount: give_back, method, reason: format!("{return_no}: {reason}"), reference: Some(sale_no.clone()) },
            user_id,
            true,
        )
        .await?;
        refund_id = sqlx::query_scalar(&tx.sql("SELECT id FROM refunds WHERE refund_no = ?")).bind(&r.refund_no).fetch_optional(&mut *tx.tx).await?;
        refund_no = Some(r.refund_no);
    } else if left == 0 && inv_total - total == 0 {
        update(tx, "invoices", &invoice_id, &[("status", V::T(Some("refunded")))]).await?;
    }
    insert(
        tx,
        "sale_returns",
        &return_id,
        &[
            ("return_no", V::T(Some(&return_no))),
            ("clinic_id", V::T(Some(&clinic_id))),
            ("sale_id", V::T(Some(sale_id))),
            ("invoice_id", V::T(Some(&invoice_id))),
            ("total", V::N(Some(total))),
            ("off_due", V::N(Some(off_due))),
            ("refunded", V::N(Some(give_back))),
            ("refund_id", V::T(refund_id.as_deref())),
            ("reason", V::T(Some(reason))),
            ("returned_by", V::T(Some(user_id))),
            ("returned_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    Ok(Returned { return_no, total, off_due, refunded: give_back, refund_no })
}

#[cfg(test)]
mod tests {
    #[test]
    fn gst_carved_out_of_mrp() {
        assert_eq!(super::tax_in(11_200, 12), 1_200);
        assert_eq!(super::tax_in(10_500, 5), 500);
        assert_eq!(super::tax_in(10_000, 0), 0);
    }
}
