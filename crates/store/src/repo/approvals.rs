//! Refund approvals (today's `refund_approvals`; mock-up packages-and-approvals.html, port step 7d). With a limit
//! set, a refund above it by someone who may not approve refunds is asked for; an approver (never the person who
//! asked, administrators excepted) approves or rejects; the counter then gives the money back from its drawer.

use super::bills::{self, RefundIn};
use super::lab::{V, insert, update};
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::billing::Method;
use clinicflow_domain::roles::Role;
use clinicflow_domain::{Paise, new_id};
use serde::{Deserialize, Serialize};

const LIMIT: &str = "billing.refund_approval_above";

/// Refunds above this (paise) need approval; 0 = never.
pub async fn limit(db: &Db) -> Result<i64> {
    let v: Option<String> = sqlx::query_scalar(&db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
        .bind(LIMIT)
        .fetch_optional(db.pool())
        .await?;
    Ok(v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v)).and_then(|v| v.parse().ok()).unwrap_or(0))
}

pub async fn set_limit(tx: &mut Tx, paise: i64) -> Result<()> {
    if paise < 0 {
        return Err(StoreError::Invalid("The limit cannot be negative".into()));
    }
    tx.set_setting(LIMIT, &paise.to_string()).await
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Approval {
    pub id: String,
    pub invoice_id: String,
    pub invoice_no: Option<String>,
    pub patient_name: Option<String>,
    pub amount: i64,
    pub method_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub status: String,
    pub requested_by: String,
    pub requested_by_name: Option<String>,
    pub requested_at: i64,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<i64>,
    pub decision_note: Option<String>,
    pub refund_no: Option<String>,
}

const ROW: &str = "SELECT a.id, a.invoice_id, i.invoice_no, TRIM(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')) AS patient_name, \
     a.amount, a.method_code, a.reason, a.reference, a.status, a.requested_by, ru.name AS requested_by_name, a.requested_at, du.name AS decided_by_name, \
     a.decided_at, a.decision_note, rf.refund_no \
     FROM refund_approvals a LEFT JOIN invoices i ON i.id = a.invoice_id LEFT JOIN patients p ON p.id = i.patient_id \
     LEFT JOIN users ru ON ru.id = a.requested_by LEFT JOIN users du ON du.id = a.decided_by LEFT JOIN refunds rf ON rf.id = a.refund_id \
     WHERE a.deleted_at IS NULL";

/// Waiting ones first, then the latest 100 others.
pub async fn list(db: &Db) -> Result<Vec<Approval>> {
    let mut v: Vec<Approval> = sqlx::query_as(&db.sql(&format!("{ROW} AND a.status = 'pending' ORDER BY a.requested_at"))).fetch_all(db.pool()).await?;
    let rest: Vec<Approval> =
        sqlx::query_as(&db.sql(&format!("{ROW} AND a.status <> 'pending' ORDER BY a.requested_at DESC LIMIT 100"))).fetch_all(db.pool()).await?;
    v.extend(rest);
    Ok(v)
}

pub async fn for_bill(db: &Db, invoice_id: &str) -> Result<Vec<Approval>> {
    Ok(sqlx::query_as(&db.sql(&format!("{ROW} AND a.invoice_id = ? ORDER BY a.requested_at DESC"))).bind(invoice_id).fetch_all(db.pool()).await?)
}

async fn one(tx: &mut Tx, id: &str) -> Result<(String, String, i64, String, String, Option<String>, String)> {
    sqlx::query_as(
        &tx.sql("SELECT invoice_id, status, amount, method_code, reason, reference, requested_by FROM refund_approvals WHERE id = ? AND deleted_at IS NULL"),
    )
    .bind(id)
    .fetch_optional(&mut *tx.tx)
    .await?
    .ok_or(StoreError::NotFound)
}

/// Ask for approval of a refund on a bill.
pub async fn request(tx: &mut Tx, invoice_id: &str, r: &RefundIn, user_id: &str) -> Result<String> {
    let reason = r.reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the money is given back".into()));
    }
    if r.method == Method::Credit {
        return Err(StoreError::Invalid("Refund by cash, UPI, card or bank".into()));
    }
    let (clinic_id, invoice_no, paid, refunded, module): (String, Option<String>, i64, i64, String) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, invoice_no, amount_paid, amount_refunded, source_module FROM invoices WHERE id = ? AND deleted_at IS NULL"))
            .bind(invoice_id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or(StoreError::NotFound)?;
    if module == "pharmacy" {
        return Err(StoreError::Invalid("Pharmacy bills are refunded by returning the medicines at the pharmacy".into()));
    }
    let waiting: i64 = sqlx::query_scalar(&tx.sql(
        "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM refund_approvals WHERE invoice_id = ? AND status IN ('pending', 'approved') AND deleted_at IS NULL",
    ))
    .bind(invoice_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    if r.amount <= 0 || r.amount + waiting > paid - refunded {
        return Err(StoreError::Invalid(format!("Only {} can still be given back on this bill", Paise((paid - refunded - waiting).max(0)))));
    }
    let id = new_id();
    insert(
        tx,
        "refund_approvals",
        &id,
        &[
            ("clinic_id", V::T(Some(&clinic_id))),
            ("invoice_id", V::T(Some(invoice_id))),
            ("amount", V::N(Some(r.amount))),
            ("method_code", V::T(Some(r.method.as_str()))),
            ("reason", V::T(Some(reason))),
            ("reference", V::T(r.reference.as_deref().map(str::trim).filter(|s| !s.is_empty()))),
            ("status", V::T(Some("pending"))),
            ("requested_by", V::T(Some(user_id))),
            ("requested_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::Accountant),
            clinic_id: Some(&clinic_id),
            kind: "billing.refund_approval",
            title: "Refund to approve".into(),
            body: format!("{} on {}: {reason}", Paise(r.amount), invoice_no.unwrap_or_default()),
            action_url: Some("/bills".into()),
            urgent: false,
        },
    )
    .await?;
    Ok(id)
}

/// Approve or reject a waiting request.
pub async fn decide(tx: &mut Tx, id: &str, approve: bool, note: Option<&str>, user_id: &str, is_admin: bool) -> Result<()> {
    let (_, status, _, _, _, _, requested_by) = one(tx, id).await?;
    if status != "pending" {
        return Err(StoreError::Conflict("This request was already decided".into()));
    }
    if requested_by == user_id && !is_admin {
        return Err(StoreError::Conflict("Someone else must approve your own request".into()));
    }
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if !approve && note.is_none() {
        return Err(StoreError::Invalid("Say why it is rejected".into()));
    }
    update(
        tx,
        "refund_approvals",
        id,
        &[
            ("status", V::T(Some(if approve { "approved" } else { "rejected" }))),
            ("decided_by", V::T(Some(user_id))),
            ("decided_at", V::N(Some(now_ms()))),
            ("decision_note", V::T(note)),
        ],
    )
    .await
}

/// Give back an approved refund (from the counter's own drawer when in cash).
pub async fn complete(tx: &mut Tx, id: &str, user_id: &str) -> Result<bills::Refunded> {
    let (invoice_id, status, amount, method, reason, reference, _) = one(tx, id).await?;
    if status != "approved" {
        return Err(StoreError::Conflict("Only an approved refund can be given back".into()));
    }
    let method: Method = serde_json::from_value(serde_json::Value::String(method)).map_err(|_| StoreError::Invalid("Unknown method".into()))?;
    let r = bills::refund(tx, &invoice_id, &RefundIn { amount, method, reason, reference }, user_id).await?;
    let refund_id: String = sqlx::query_scalar(&tx.sql("SELECT id FROM refunds WHERE refund_no = ?")).bind(&r.refund_no).fetch_one(&mut *tx.tx).await?;
    update(tx, "refund_approvals", id, &[("status", V::T(Some("completed"))), ("refund_id", V::T(Some(&refund_id)))]).await?;
    Ok(r)
}

/// Withdraw a request that was not given back yet.
pub async fn cancel(tx: &mut Tx, id: &str) -> Result<()> {
    let (_, status, ..) = one(tx, id).await?;
    if status != "pending" && status != "approved" {
        return Err(StoreError::Conflict("This request is already closed".into()));
    }
    update(tx, "refund_approvals", id, &[("status", V::T(Some("cancelled")))]).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct Decision {
    pub approve: bool,
    #[serde(default)]
    pub note: Option<String>,
}
