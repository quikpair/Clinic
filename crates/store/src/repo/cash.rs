//! Cash drawers (today's `cash_shifts` and petty cash `expenses`; mock-up cash-and-payouts.html, port step 7c).
//! One open drawer per person. Cash they take or give back while it is open goes into it. Closing counts the cash:
//! expected = float + cash taken − cash given back − petty cash; a difference needs a reason.

use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};
use sqlx::AnyConnection;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Shift {
    pub id: String,
    pub user_id: String,
    pub user_name: Option<String>,
    pub status: String,
    pub opening_float: i64,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    pub expected: Option<i64>,
    pub counted: Option<i64>,
    pub difference: Option<i64>,
    pub close_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Move {
    pub kind: String,
    pub number: String,
    pub who: Option<String>,
    pub amount: i64,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Expense {
    pub id: String,
    pub category: String,
    pub amount: i64,
    pub note: Option<String>,
    pub spent_at: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Sums {
    pub cash_in: i64,
    pub receipts: i64,
    pub given_back: i64,
    pub petty: i64,
    pub expected: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Drawer {
    #[serde(flatten)]
    pub shift: Shift,
    #[serde(flatten)]
    pub sums: Sums,
    pub moves: Vec<Move>,
    pub expenses: Vec<Expense>,
}

const SHIFT: &str = "SELECT s.id, s.user_id, u.name AS user_name, s.status, s.opening_float, s.opened_at, s.closed_at, s.expected, s.counted, s.difference, s.close_reason \
     FROM cash_shifts s LEFT JOIN users u ON u.id = s.user_id WHERE s.deleted_at IS NULL";

async fn sums(c: &mut AnyConnection, sql: impl Fn(&str) -> String, shift_id: &str, float: i64) -> Result<Sums> {
    let (cash_in, receipts): (i64, i64) = sqlx::query_as(&sql(
        "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT), CAST(COUNT(*) AS BIGINT) FROM payments WHERE cash_shift_id = ? AND method_code = 'cash' AND deleted_at IS NULL",
    ))
    .bind(shift_id)
    .fetch_one(&mut *c)
    .await?;
    let given_back: i64 = sqlx::query_scalar(&sql(
        "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM refunds WHERE cash_shift_id = ? AND method_code = 'cash' AND deleted_at IS NULL",
    ))
    .bind(shift_id)
    .fetch_one(&mut *c)
    .await?;
    let petty: i64 = sqlx::query_scalar(&sql(
        "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM expenses WHERE cash_shift_id = ? AND status = 'paid' AND deleted_at IS NULL",
    ))
    .bind(shift_id)
    .fetch_one(&mut *c)
    .await?;
    Ok(Sums { cash_in, receipts, given_back, petty, expected: float + cash_in - given_back - petty })
}

/// The person's open drawer, if any.
pub(crate) async fn open_shift(tx: &mut Tx, user_id: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(&tx.sql("SELECT id FROM cash_shifts WHERE user_id = ? AND status = 'open' AND deleted_at IS NULL"))
        .bind(user_id)
        .fetch_optional(&mut *tx.tx)
        .await?)
}

const NEEDS: &str = "billing.cash_needs_drawer";

/// Whether cash is refused from people without an open drawer (off until an administrator turns it on).
pub async fn needs_drawer(db: &Db) -> Result<bool> {
    let q = db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL");
    let v: Option<String> = sqlx::query_scalar(&q).bind(NEEDS).fetch_optional(db.pool()).await?;
    Ok(v.is_some_and(|v| v.contains("yes")))
}

pub async fn set_needs_drawer(tx: &mut Tx, on: bool) -> Result<()> {
    tx.set_setting(NEEDS, if on { "yes" } else { "no" }).await
}

/// The drawer cash goes into or comes out of. With the rule on it must be open, and in the same clinic.
pub(crate) async fn drawer_for(tx: &mut Tx, user_id: &str, clinic_id: &str) -> Result<Option<String>> {
    let open: Option<(String, String)> =
        sqlx::query_as(&tx.sql("SELECT id, clinic_id FROM cash_shifts WHERE user_id = ? AND status = 'open' AND deleted_at IS NULL"))
            .bind(user_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
    if open.as_ref().is_none_or(|o| o.1 != clinic_id) {
        let q = tx.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL");
        let rule: Option<String> = sqlx::query_scalar(&q).bind(NEEDS).fetch_optional(&mut *tx.tx).await?;
        if rule.is_some_and(|v| v.contains("yes")) {
            return Err(StoreError::Conflict(match open {
                None => "Open your cash drawer first, then take or give cash.".into(),
                Some(_) => "Your cash drawer is open in another clinic. Close it, then open one here.".into(),
            }));
        }
    }
    Ok(open.map(|o| o.0))
}

async fn drawer(db: &Db, shift: Shift) -> Result<Drawer> {
    let mut c = db.pool().acquire().await?;
    let sums = sums(&mut c, |q| db.sql(q), &shift.id, shift.opening_float).await?;
    let mut moves: Vec<Move> = sqlx::query_as(&db.sql(
        "SELECT CAST('in' AS TEXT) AS kind, p.receipt_no AS number, TRIM(COALESCE(pt.given_name, '') || ' ' || COALESCE(pt.family_name, '')) AS who, p.amount, p.paid_at AS at FROM payments p LEFT JOIN patients pt ON pt.id = p.patient_id \
         WHERE p.cash_shift_id = ? AND p.method_code = 'cash' AND p.deleted_at IS NULL",
    ))
    .bind(&shift.id)
    .fetch_all(db.pool())
    .await?;
    let back: Vec<Move> = sqlx::query_as(&db.sql(
        "SELECT CAST('back' AS TEXT) AS kind, refund_no AS number, reason AS who, amount, refunded_at AS at FROM refunds WHERE cash_shift_id = ? AND method_code = 'cash' AND deleted_at IS NULL",
    ))
    .bind(&shift.id)
    .fetch_all(db.pool())
    .await?;
    moves.extend(back);
    moves.sort_by_key(|m| std::cmp::Reverse(m.at));
    let expenses: Vec<Expense> = sqlx::query_as(&db.sql(
        "SELECT id, category, amount, note, spent_at FROM expenses WHERE cash_shift_id = ? AND status = 'paid' AND deleted_at IS NULL ORDER BY spent_at DESC",
    ))
    .bind(&shift.id)
    .fetch_all(db.pool())
    .await?;
    Ok(Drawer { shift, sums, moves, expenses })
}

/// The person's open drawer with its cash.
pub async fn current(db: &Db, user_id: &str) -> Result<Option<Drawer>> {
    let s: Option<Shift> = sqlx::query_as(&db.sql(&format!("{SHIFT} AND s.user_id = ? AND s.status = 'open'"))).bind(user_id).fetch_optional(db.pool()).await?;
    match s {
        Some(s) => Ok(Some(drawer(db, s).await?)),
        None => Ok(None),
    }
}

/// One drawer (for the accountant).
pub async fn get(db: &Db, id: &str) -> Result<Drawer> {
    let s: Shift = sqlx::query_as(&db.sql(&format!("{SHIFT} AND s.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    drawer(db, s).await
}

/// Every drawer opened on a day; open ones with what they should hold now.
pub async fn day(db: &Db, day: &str) -> Result<Vec<Shift>> {
    let start = crate::db::day_ms(day);
    let mut v: Vec<Shift> = sqlx::query_as(&db.sql(&format!("{SHIFT} AND s.opened_at >= ? AND s.opened_at < ? ORDER BY s.opened_at")))
        .bind(start)
        .bind(start + 86_400_000)
        .fetch_all(db.pool())
        .await?;
    let mut c = db.pool().acquire().await?;
    for s in v.iter_mut().filter(|s| s.status == "open") {
        s.expected = Some(sums(&mut c, |q| db.sql(q), &s.id, s.opening_float).await?.expected);
    }
    Ok(v)
}

pub async fn open(tx: &mut Tx, user_id: &str, clinic_id: &str, float: i64) -> Result<String> {
    if float < 0 {
        return Err(StoreError::Invalid("The float cannot be negative".into()));
    }
    if open_shift(tx, user_id).await?.is_some() {
        return Err(StoreError::Conflict("Your drawer is already open".into()));
    }
    let id = new_id();
    insert(
        tx,
        "cash_shifts",
        &id,
        &[
            ("clinic_id", V::T(Some(clinic_id))),
            ("user_id", V::T(Some(user_id))),
            ("status", V::T(Some("open"))),
            ("opening_float", V::N(Some(float))),
            ("opened_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    Ok(id)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExpenseIn {
    pub category: String,
    pub amount: i64,
    #[serde(default)]
    pub note: Option<String>,
}

/// Cash for a clinic's bill out of the person's open drawer there, if it holds enough. Returns the drawer.
pub(crate) async fn take_out(tx: &mut Tx, user_id: &str, clinic_id: &str, amount: i64) -> Result<String> {
    let shift = open_shift(tx, user_id).await?.ok_or_else(|| StoreError::Invalid("Open your drawer first".into()))?;
    let (at, float): (String, i64) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, opening_float FROM cash_shifts WHERE id = ?")).bind(&shift).fetch_one(&mut *tx.tx).await?;
    if at != clinic_id {
        return Err(StoreError::Conflict("Your drawer is open in another clinic".into()));
    }
    let db = tx.db().clone();
    let have = sums(tx.conn(), |q| db.sql(q), &shift, float).await?.expected;
    if amount > have {
        return Err(StoreError::Invalid(format!("The drawer should only have {}", clinicflow_domain::Paise(have))));
    }
    Ok(shift)
}

/// Petty cash out of the person's open drawer.
pub async fn spend(tx: &mut Tx, user_id: &str, e: &ExpenseIn) -> Result<()> {
    let category = e.category.trim();
    if category.is_empty() {
        return Err(StoreError::Invalid("Say what the money was for".into()));
    }
    if e.amount <= 0 {
        return Err(StoreError::Invalid("Give the amount".into()));
    }
    let shift = open_shift(tx, user_id).await?.ok_or_else(|| StoreError::Invalid("Open your drawer first".into()))?;
    let (clinic_id, float): (String, i64) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, opening_float FROM cash_shifts WHERE id = ?")).bind(&shift).fetch_one(&mut *tx.tx).await?;
    let db = tx.db().clone();
    let have = sums(tx.conn(), |q| db.sql(q), &shift, float).await?.expected;
    if e.amount > have {
        return Err(StoreError::Invalid(format!("The drawer should only have {}", clinicflow_domain::Paise(have))));
    }
    let account = super::accounts::account_for(tx, "cash").await?;
    insert(
        tx,
        "expenses",
        &new_id(),
        &[
            ("clinic_id", V::T(Some(&clinic_id))),
            ("cash_shift_id", V::T(Some(&shift))),
            ("payment_account_id", V::T(Some(&account))),
            ("category", V::T(Some(category))),
            ("amount", V::N(Some(e.amount))),
            ("note", V::T(e.note.as_deref().map(str::trim).filter(|s| !s.is_empty()))),
            ("spent_by", V::T(Some(user_id))),
            ("spent_at", V::N(Some(now_ms()))),
        ],
    )
    .await
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloseIn {
    pub counted: i64,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Closed {
    pub expected: i64,
    pub counted: i64,
    pub difference: i64,
}

/// Count the cash and close the person's drawer.
pub async fn close(tx: &mut Tx, user_id: &str, c: &CloseIn) -> Result<Closed> {
    if c.counted < 0 {
        return Err(StoreError::Invalid("Counted cash cannot be negative".into()));
    }
    let shift = open_shift(tx, user_id).await?.ok_or_else(|| StoreError::Invalid("Your drawer is not open".into()))?;
    let float: i64 = sqlx::query_scalar(&tx.sql("SELECT opening_float FROM cash_shifts WHERE id = ?")).bind(&shift).fetch_one(&mut *tx.tx).await?;
    let db = tx.db().clone();
    let expected = sums(tx.conn(), |q| db.sql(q), &shift, float).await?.expected;
    let difference = c.counted - expected;
    let reason = c.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    if difference != 0 && reason.is_none() {
        return Err(StoreError::Invalid(format!(
            "The drawer is {} by {}. Say why.",
            if difference < 0 { "short" } else { "over" },
            clinicflow_domain::Paise(difference.abs())
        )));
    }
    update(
        tx,
        "cash_shifts",
        &shift,
        &[
            ("status", V::T(Some("closed"))),
            ("closed_at", V::N(Some(now_ms()))),
            ("expected", V::N(Some(expected))),
            ("counted", V::N(Some(c.counted))),
            ("difference", V::N(Some(difference))),
            ("close_reason", V::T(reason)),
        ],
    )
    .await?;
    Ok(Closed { expected, counted: c.counted, difference })
}
