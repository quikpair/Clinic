//! Bank and cash accounts (mock-up docs/mockups/accounts.html, port step 14a): where each way of paying puts its
//! money, money moved between accounts, and a statement with a running balance.

use super::lab::{V, insert, update};
use crate::db::{Tx, day_ms, now_ms};
use crate::{Db, Result, StoreError};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CASH: &str = "cash";
pub const BANK: &str = "bank";
/// The ways of paying that point at an account. A cheque goes where bank transfers go.
pub const METHODS: [(&str, &str); 5] = [("cash", "Cash"), ("upi", "UPI"), ("card", "Card"), ("bank", "Bank transfer and cheque"), ("online", "Online payment")];
const DAY: i64 = 86_400_000;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub opening_balance: i64,
    pub is_active: i64,
}

fn built_in(id: &str) -> Account {
    let (name, kind) = if id == CASH { ("Cash in hand", "cash") } else { ("Bank", "bank") };
    Account { id: id.into(), name: name.into(), kind: kind.into(), opening_balance: 0, is_active: 1 }
}

/// Every account, the two built-in ones first.
pub async fn all(tx: &mut Tx) -> Result<Vec<Account>> {
    let q = tx.sql("SELECT id, name, kind, opening_balance, is_active FROM payment_accounts WHERE deleted_at IS NULL ORDER BY created_at, id");
    let mut rows: Vec<Account> = sqlx::query_as(&q).fetch_all(&mut *tx.tx).await?;
    let mut out = vec![];
    for id in [CASH, BANK] {
        let at = rows.iter().position(|a| a.id == id);
        out.push(at.map(|i| rows.remove(i)).unwrap_or_else(|| built_in(id)));
    }
    out.extend(rows);
    Ok(out)
}

fn usual(method: &str) -> &'static str {
    if method == "cash" { CASH } else { BANK }
}

fn way(method: &str) -> &str {
    if method == "cheque" { "bank" } else { method }
}

/// The account this way of paying uses now.
pub(crate) async fn account_for(tx: &mut Tx, method: &str) -> Result<String> {
    let set = tx.setting(&format!("account.{}", way(method))).await?;
    Ok(set.filter(|s| !s.is_empty()).unwrap_or_else(|| usual(method).into()))
}

#[derive(Debug, Clone, Deserialize)]
pub struct AccountIn {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub opening_balance: i64,
    pub is_active: bool,
}

pub async fn save(tx: &mut Tx, a: &AccountIn) -> Result<String> {
    let name = a.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(StoreError::Invalid("Give the account a name (up to 60 letters)".into()));
    }
    if !["cash", "bank", "wallet"].contains(&a.kind.as_str()) {
        return Err(StoreError::Invalid("Choose cash, bank or wallet".into()));
    }
    let known = all(tx).await?;
    if known.iter().any(|k| Some(&k.id) != a.id.as_ref() && k.name.eq_ignore_ascii_case(name)) {
        return Err(StoreError::Invalid("Another account has this name".into()));
    }
    let id = match &a.id {
        Some(id) if known.iter().any(|k| &k.id == id) => id.clone(),
        Some(_) => return Err(StoreError::NotFound),
        None => new_id(),
    };
    if !a.is_active {
        for (m, label) in METHODS {
            if account_for(tx, m).await? == id {
                return Err(StoreError::Conflict(format!("{label} goes to this account. Choose another account for it first.")));
            }
        }
    }
    let row = [
        ("name", V::T(Some(name))),
        ("kind", V::T(Some(a.kind.as_str()))),
        ("opening_balance", V::N(Some(a.opening_balance))),
        ("is_active", V::N(Some(a.is_active.into()))),
    ];
    let stored: i64 =
        sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM payment_accounts WHERE id = ?")).bind(&id).fetch_one(&mut *tx.tx).await?;
    if stored > 0 {
        update(tx, "payment_accounts", &id, &row).await?;
    } else {
        let [a, b, c, d] = row;
        insert(tx, "payment_accounts", &id, &[a, b, c, d, ("created_at", V::N(Some(now_ms())))]).await?;
    }
    Ok(id)
}

/// Where each way of paying goes, from now on. What was paid before stays where it is.
pub async fn set_ways(tx: &mut Tx, ways: &BTreeMap<String, String>) -> Result<()> {
    let known = all(tx).await?;
    for (method, account) in ways {
        if !METHODS.iter().any(|(m, _)| m == method) || !known.iter().any(|a| &a.id == account && a.is_active == 1) {
            return Err(StoreError::Invalid("Choose an account in use for each way of paying".into()));
        }
        if &account_for(tx, method).await? != account {
            tx.set_setting(&format!("account.{method}"), account).await?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct MoveIn {
    /// Empty: money from outside.
    #[serde(default)]
    pub from: String,
    /// Empty: money that left the clinic.
    #[serde(default)]
    pub to: String,
    pub amount: i64,
    pub day: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub reference: String,
}

pub async fn move_money(tx: &mut Tx, m: &MoveIn, user_id: &str) -> Result<String> {
    if m.amount <= 0 {
        return Err(StoreError::Invalid("Give the amount".into()));
    }
    if m.from == m.to {
        return Err(StoreError::Invalid("Choose two different accounts".into()));
    }
    let known = all(tx).await?;
    if [&m.from, &m.to].iter().any(|i| !i.is_empty() && !known.iter().any(|a| &a.id == *i && a.is_active == 1)) {
        return Err(StoreError::Invalid("Choose an account in use".into()));
    }
    let note = m.note.trim();
    if (m.from.is_empty() || m.to.is_empty()) && note.is_empty() {
        return Err(StoreError::Invalid("Say what the money was for".into()));
    }
    let start = day_ms(&m.day);
    if start == 0 || start > now_ms() {
        return Err(StoreError::Invalid("Pick the day, not later than today".into()));
    }
    let id = new_id();
    let at = if m.day == crate::today() { now_ms() } else { start + DAY / 2 };
    let some = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
    let (from, to, note, reference) = (some(&m.from), some(&m.to), some(note), some(&m.reference));
    insert(
        tx,
        "account_moves",
        &id,
        &[
            ("from_account_id", V::T(from.as_deref())),
            ("to_account_id", V::T(to.as_deref())),
            ("amount", V::N(Some(m.amount))),
            ("note", V::T(note.as_deref())),
            ("reference", V::T(reference.as_deref())),
            ("moved_by", V::T(Some(user_id))),
            ("moved_at", V::N(Some(at))),
        ],
    )
    .await?;
    Ok(id)
}

/// A move written down by mistake no longer counts.
pub async fn cancel_move(tx: &mut Tx, id: &str) -> Result<()> {
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM account_moves WHERE id = ? AND cancelled_at IS NULL AND deleted_at IS NULL");
    let n: i64 = sqlx::query_scalar(&q).bind(id).fetch_one(&mut *tx.tx).await?;
    if n == 0 {
        return Err(StoreError::NotFound);
    }
    update(tx, "account_moves", id, &[("cancelled_at", V::N(Some(now_ms())))]).await
}

/// All money in (+) and out (−): account, time, amount. The bank and the gateway keep their fee before it arrives.
const FLOW: &str = "\
    SELECT COALESCE(payment_account_id, CASE WHEN method_code = 'cash' THEN 'cash' ELSE 'bank' END) AS account, paid_at AS at, amount - charge_amount AS amount, 'payment' AS kind, id FROM payments WHERE status = 'completed' AND deleted_at IS NULL \
    UNION ALL SELECT COALESCE(payment_account_id, CASE WHEN method_code = 'cash' THEN 'cash' ELSE 'bank' END), refunded_at, -amount, 'refund', id FROM refunds WHERE deleted_at IS NULL \
    UNION ALL SELECT COALESCE(payment_account_id, 'cash'), spent_at, -amount, 'expense', id FROM expenses WHERE status = 'paid' AND deleted_at IS NULL \
    UNION ALL SELECT COALESCE(payment_account_id, CASE WHEN method_code = 'cash' THEN 'cash' ELSE 'bank' END), paid_at, -amount, 'payout', id FROM payouts WHERE deleted_at IS NULL \
    UNION ALL SELECT COALESCE(payment_account_id, CASE WHEN method = 'cash' THEN 'cash' ELSE 'bank' END), created_at, amount, 'supplier', id FROM supplier_ledger_entries WHERE kind = 'payment' AND deleted_at IS NULL \
    UNION ALL SELECT from_account_id, moved_at, -amount, 'out', id FROM account_moves WHERE from_account_id IS NOT NULL AND cancelled_at IS NULL AND deleted_at IS NULL \
    UNION ALL SELECT to_account_id, moved_at, amount, 'in', id FROM account_moves WHERE to_account_id IS NOT NULL AND cancelled_at IS NULL AND deleted_at IS NULL";

#[derive(Debug, Clone, Serialize)]
pub struct Balance {
    #[serde(flatten)]
    pub account: Account,
    pub balance: i64,
    /// The ways of paying that go here.
    pub ways: Vec<String>,
}

pub async fn balances(db: &Db) -> Result<Vec<Balance>> {
    let mut tx = db.begin().await?;
    let q = tx.sql(&format!("SELECT f.account, CAST(SUM(f.amount) AS BIGINT) FROM ({FLOW}) f GROUP BY f.account"));
    let sums: Vec<(String, i64)> = sqlx::query_as(&q).fetch_all(&mut *tx.tx).await?;
    let mut ways: Vec<(String, String)> = vec![];
    for (m, _) in METHODS {
        ways.push((account_for(&mut tx, m).await?, m.into()));
    }
    Ok(all(&mut tx)
        .await?
        .into_iter()
        .map(|a| Balance {
            balance: a.opening_balance + sums.iter().find(|s| s.0 == a.id).map_or(0, |s| s.1),
            ways: ways.iter().filter(|w| w.0 == a.id).map(|w| w.1.clone()).collect(),
            account: a,
        })
        .collect())
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct Raw {
    at: i64,
    amount: i64,
    kind: String,
    id: String,
    no: Option<String>,
    who: Option<String>,
    note: Option<String>,
    source: Option<String>,
    paid_to: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub at: i64,
    pub day: String,
    pub what: String,
    pub detail: String,
    /// + in, − out.
    pub amount: i64,
    pub balance: i64,
    /// Set for money moved by hand, which can be cancelled.
    pub move_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Statement {
    pub account: Account,
    pub from: String,
    pub to: String,
    pub before: i64,
    pub money_in: i64,
    pub money_out: i64,
    pub balance: i64,
    pub entries: Vec<Entry>,
}

pub async fn statement(db: &Db, id: &str, from: &str, to: &str) -> Result<Statement> {
    let (start, end) = (day_ms(from), day_ms(to) + DAY);
    if start == 0 || end == DAY || end <= start {
        return Err(StoreError::Invalid("Pick the first and the last day".into()));
    }
    if end - start > 366 * DAY {
        return Err(StoreError::Invalid("A statement covers at most a year".into()));
    }
    let mut tx = db.begin().await?;
    let accounts = all(&mut tx).await?;
    let account = accounts.iter().find(|a| a.id == id).cloned().ok_or(StoreError::NotFound)?;
    let q = tx.sql(&format!("SELECT CAST(COALESCE(SUM(f.amount), 0) AS BIGINT) FROM ({FLOW}) f WHERE f.account = ? AND f.at < ?"));
    let earlier: i64 = sqlx::query_scalar(&q).bind(id).bind(start).fetch_one(&mut *tx.tx).await?;
    let q = tx.sql(&format!(
        "SELECT f.at, f.amount, f.kind, f.id, \
           COALESCE(p.receipt_no, r.refund_no, o.payout_no, s.reference_no) AS no, \
           COALESCE(pp.full_name, rp.full_name, d.name, sp.name) AS who, \
           COALESCE(e.category, s.notes) AS note, e.source, e.paid_to \
         FROM ({FLOW}) f \
         LEFT JOIN payments p ON f.kind = 'payment' AND p.id = f.id LEFT JOIN patients pp ON pp.id = p.patient_id \
         LEFT JOIN refunds r ON f.kind = 'refund' AND r.id = f.id LEFT JOIN patients rp ON rp.id = r.patient_id \
         LEFT JOIN expenses e ON f.kind = 'expense' AND e.id = f.id \
         LEFT JOIN payouts o ON f.kind = 'payout' AND o.id = f.id LEFT JOIN practitioners d ON d.id = o.practitioner_id \
         LEFT JOIN supplier_ledger_entries s ON f.kind = 'supplier' AND s.id = f.id LEFT JOIN suppliers sp ON sp.id = s.supplier_id \
         WHERE f.account = ? AND f.at >= ? AND f.at < ? ORDER BY f.at, f.id"
    ));
    let rows: Vec<Raw> = sqlx::query_as(&q).bind(id).bind(start).bind(end).fetch_all(&mut *tx.tx).await?;
    let q = tx.sql("SELECT id, from_account_id, to_account_id, note, reference FROM account_moves WHERE moved_at >= ? AND moved_at < ?");
    type Moved = (String, Option<String>, Option<String>, Option<String>, Option<String>);
    let moves: Vec<Moved> = sqlx::query_as(&q).bind(start).bind(end).fetch_all(&mut *tx.tx).await?;
    let name = |i: &str| accounts.iter().find(|a| a.id == i).map(|a| a.name.clone()).unwrap_or_default();

    let before = account.opening_balance + earlier;
    let (mut balance, mut money_in, mut money_out) = (before, 0, 0);
    let mut entries = vec![];
    for r in rows {
        balance += r.amount;
        if r.amount >= 0 {
            money_in += r.amount
        } else {
            money_out -= r.amount
        }
        let moved = moves.iter().find(|m| m.0 == r.id);
        let what = match (r.kind.as_str(), moved) {
            ("payment", _) => "Receipt".into(),
            ("refund", _) => "Refund".into(),
            ("expense", _) if r.source.as_deref() == Some("drawer") => "Petty cash".into(),
            ("expense", _) => "Expense".into(),
            ("payout", _) => "Paid to doctor".into(),
            ("supplier", _) => "Paid to supplier".into(),
            ("in", Some((_, Some(f), ..))) => format!("Moved from {}", name(f)),
            ("out", Some((_, _, Some(t), ..))) => format!("Moved to {}", name(t)),
            ("in", _) => "Money in".into(),
            _ => "Money out".into(),
        };
        let parts = match moved {
            Some(m) => [m.3.clone(), m.4.clone(), None],
            None => [r.no, r.who.or(r.paid_to), r.note],
        };
        let detail = parts.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        entries.push(Entry { at: r.at, day: crate::db::day_of(r.at), what, detail, amount: r.amount, balance, move_id: moved.map(|m| m.0.clone()) });
    }
    Ok(Statement { account, from: from.into(), to: to.into(), before, money_in, money_out, balance, entries })
}
