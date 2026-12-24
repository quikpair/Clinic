//! Doctors' revenue share and payouts (today's `practitioner_fee_rules`, `practitioner_earnings`, `payouts`;
//! mock-up cash-and-payouts.html, port step 7c). A bill line naming a doctor earns a share when the bill is fully
//! paid; a refund takes back the same part (from the next payout when the share was already paid out).

use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::billing::Method;
use clinicflow_domain::share::{self, Kind, Rule};
use clinicflow_domain::{new_id, numbering};
use serde::{Deserialize, Serialize};

fn kind(s: &str) -> Kind {
    if s == "fixed" { Kind::Fixed } else { Kind::Percent }
}

fn kind_str(k: Kind) -> &'static str {
    match k {
        Kind::Percent => "percent",
        Kind::Fixed => "fixed",
    }
}

type RuleRow = (String, Option<String>, Option<String>, String, i64, String, Option<String>);

async fn rules_of(tx: &mut Tx, practitioner_id: &str) -> Result<Vec<Rule>> {
    let rows: Vec<RuleRow> = sqlx::query_as(&tx.sql(
        "SELECT id, service_id, clinic_id, kind, value, effective_from, effective_to FROM practitioner_fee_rules WHERE practitioner_id = ? AND deleted_at IS NULL",
    ))
    .bind(practitioner_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    Ok(rows.into_iter().map(|(id, service_id, clinic_id, k, value, from, to)| Rule { id, service_id, clinic_id, kind: kind(&k), value, from, to }).collect())
}

/// Called when a bill becomes fully paid: one share per line that names a doctor with a rule.
pub(crate) async fn earn(tx: &mut Tx, invoice_id: &str) -> Result<()> {
    let done: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM practitioner_earnings WHERE invoice_id = ? AND kind = 'share'"))
        .bind(invoice_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if done > 0 {
        return Ok(());
    }
    let (clinic_id, day): (String, String) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, visit_date FROM invoices WHERE id = ?")).bind(invoice_id).fetch_one(&mut *tx.tx).await?;
    let lines: Vec<(String, String, Option<String>, i64, i64, i64)> = sqlx::query_as(&tx.sql(
        "SELECT id, practitioner_id, service_id, quantity, total, tax_amount FROM invoice_items \
         WHERE invoice_id = ? AND practitioner_id IS NOT NULL AND medicine_id IS NULL AND deleted_at IS NULL",
    ))
    .bind(invoice_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    for (item, doctor, service, qty, total, tax) in lines {
        let rules = rules_of(tx, &doctor).await?;
        let Some(rule) = share::pick(&rules, service.as_deref(), &clinic_id, &day) else { continue };
        let base = total - tax;
        let amount = share::share(rule, base, qty);
        if amount == 0 {
            continue;
        }
        insert(
            tx,
            "practitioner_earnings",
            &new_id(),
            &[
                ("practitioner_id", V::T(Some(&doctor))),
                ("clinic_id", V::T(Some(&clinic_id))),
                ("invoice_id", V::T(Some(invoice_id))),
                ("invoice_item_id", V::T(Some(&item))),
                ("rule_id", V::T(Some(&rule.id))),
                ("kind", V::T(Some("share"))),
                ("base", V::N(Some(base))),
                ("amount", V::N(Some(amount))),
                ("status", V::T(Some("earned"))),
                ("earned_at", V::N(Some(now_ms()))),
            ],
        )
        .await?;
    }
    Ok(())
}

/// Called after a refund: `refunded` is everything given back on the bill so far.
pub(crate) async fn take_back(tx: &mut Tx, invoice_id: &str, refund_id: &str, refunded: i64) -> Result<()> {
    let total: i64 = sqlx::query_scalar(&tx.sql("SELECT total FROM invoices WHERE id = ?")).bind(invoice_id).fetch_one(&mut *tx.tx).await?;
    let shares: Vec<(String, String, String, i64, i64)> = sqlx::query_as(&tx.sql(
        "SELECT invoice_item_id, practitioner_id, clinic_id, base, amount FROM practitioner_earnings WHERE invoice_id = ? AND kind = 'share' AND deleted_at IS NULL",
    ))
    .bind(invoice_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    for (item, doctor, clinic_id, base, amount) in shares {
        let already: i64 = sqlx::query_scalar(&tx.sql(
            "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM practitioner_earnings WHERE invoice_item_id = ? AND kind = 'taken_back' AND deleted_at IS NULL",
        ))
        .bind(&item)
        .fetch_one(&mut *tx.tx)
        .await?;
        let more = share::taken_back(amount, refunded, total) + already; // `already` is negative
        if more <= 0 {
            continue;
        }
        insert(
            tx,
            "practitioner_earnings",
            &new_id(),
            &[
                ("practitioner_id", V::T(Some(&doctor))),
                ("clinic_id", V::T(Some(&clinic_id))),
                ("invoice_id", V::T(Some(invoice_id))),
                ("invoice_item_id", V::T(Some(&item))),
                ("refund_id", V::T(Some(refund_id))),
                ("kind", V::T(Some("taken_back"))),
                ("base", V::N(Some(base))),
                ("amount", V::N(Some(-more))),
                ("status", V::T(Some("earned"))),
                ("earned_at", V::N(Some(now_ms()))),
            ],
        )
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------- shares (rules)

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct RuleView {
    pub id: String,
    pub practitioner_id: String,
    pub practitioner_name: Option<String>,
    pub service_id: Option<String>,
    pub service_name: Option<String>,
    pub clinic_id: Option<String>,
    pub kind: String,
    pub value: i64,
    pub effective_from: String,
    pub effective_to: Option<String>,
}

pub async fn rules(db: &Db) -> Result<Vec<RuleView>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT r.id, r.practitioner_id, d.name AS practitioner_name, r.service_id, s.name AS service_name, r.clinic_id, r.kind, r.value, r.effective_from, r.effective_to \
         FROM practitioner_fee_rules r LEFT JOIN practitioners d ON d.id = r.practitioner_id LEFT JOIN services s ON s.id = r.service_id \
         WHERE r.deleted_at IS NULL ORDER BY d.name, r.service_id, r.effective_from DESC",
    ))
    .fetch_all(db.pool())
    .await?)
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuleIn {
    pub practitioner_id: String,
    #[serde(default)]
    pub service_id: Option<String>,
    #[serde(default)]
    pub clinic_id: Option<String>,
    pub kind: Kind,
    pub value: i64,
    #[serde(default)]
    pub effective_from: Option<String>,
}

pub async fn add_rule(tx: &mut Tx, r: &RuleIn, user_id: &str) -> Result<String> {
    share::check(r.kind, r.value).map_err(|e| StoreError::Invalid(e.into()))?;
    let doctor: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM practitioners WHERE id = ? AND deleted_at IS NULL"))
        .bind(&r.practitioner_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if doctor == 0 {
        return Err(StoreError::Invalid("Pick the doctor".into()));
    }
    let from = r.effective_from.clone().filter(|d| d.len() == 10).unwrap_or_else(today);
    let service = r.service_id.as_deref().filter(|s| !s.is_empty());
    let clinic = r.clinic_id.as_deref().filter(|s| !s.is_empty());
    let id = new_id();
    insert(
        tx,
        "practitioner_fee_rules",
        &id,
        &[
            ("practitioner_id", V::T(Some(&r.practitioner_id))),
            ("service_id", V::T(service)),
            ("clinic_id", V::T(clinic)),
            ("kind", V::T(Some(kind_str(r.kind)))),
            ("value", V::N(Some(r.value))),
            ("effective_from", V::T(Some(&from))),
            ("created_by", V::T(Some(user_id))),
        ],
    )
    .await?;
    Ok(id)
}

/// Stop a rule from today on (bills already paid keep their shares).
pub async fn end_rule(tx: &mut Tx, id: &str) -> Result<()> {
    let from: String = sqlx::query_scalar(&tx.sql("SELECT effective_from FROM practitioner_fee_rules WHERE id = ? AND deleted_at IS NULL"))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
    let day = today();
    if from >= day {
        // Never used: remove it.
        return update(tx, "practitioner_fee_rules", id, &[("deleted_at", V::N(Some(now_ms())))]).await;
    }
    let yesterday = crate::day_of(crate::db::day_ms(&day) - 1);
    update(tx, "practitioner_fee_rules", id, &[("effective_to", V::T(Some(&yesterday)))]).await
}

// ---------------------------------------------------------------- what is owed, statements, payouts

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Due {
    pub practitioner_id: String,
    pub name: Option<String>,
    pub lines: i64,
    pub taken_back: i64,
    pub since: i64,
    pub amount: i64,
}

fn end_of(upto: &str) -> i64 {
    crate::db::day_ms(upto) + 86_400_000
}

/// Who is owed what for shares earned up to a day.
pub async fn due(db: &Db, upto: &str) -> Result<Vec<Due>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT e.practitioner_id, d.name, CAST(COUNT(*) AS BIGINT) AS lines, \
         CAST(COALESCE(SUM(CASE WHEN e.amount < 0 THEN -e.amount ELSE 0 END), 0) AS BIGINT) AS taken_back, MIN(e.earned_at) AS since, \
         CAST(SUM(e.amount) AS BIGINT) AS amount \
         FROM practitioner_earnings e LEFT JOIN practitioners d ON d.id = e.practitioner_id \
         WHERE e.status = 'earned' AND e.earned_at < ? AND e.deleted_at IS NULL GROUP BY e.practitioner_id, d.name HAVING SUM(e.amount) <> 0 ORDER BY d.name",
    ))
    .bind(end_of(upto))
    .fetch_all(db.pool())
    .await?)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Line {
    pub id: String,
    pub kind: String,
    pub description: Option<String>,
    pub invoice_no: Option<String>,
    pub patient_name: Option<String>,
    pub refund_no: Option<String>,
    pub rule_kind: Option<String>,
    pub rule_value: Option<i64>,
    pub base: i64,
    pub amount: i64,
    pub earned_at: i64,
}

const LINES: &str = "SELECT e.id, e.kind, it.description, i.invoice_no, TRIM(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')) AS patient_name, rf.refund_no, r.kind AS rule_kind, r.value AS rule_value, e.base, e.amount, e.earned_at \
     FROM practitioner_earnings e LEFT JOIN invoice_items it ON it.id = e.invoice_item_id LEFT JOIN invoices i ON i.id = e.invoice_id \
     LEFT JOIN patients p ON p.id = i.patient_id LEFT JOIN refunds rf ON rf.id = e.refund_id LEFT JOIN practitioner_fee_rules r ON r.id = e.rule_id \
     WHERE e.deleted_at IS NULL";

/// The lines a doctor would be paid for now.
pub async fn statement(db: &Db, practitioner_id: &str, upto: &str) -> Result<Vec<Line>> {
    Ok(sqlx::query_as(&db.sql(&format!("{LINES} AND e.practitioner_id = ? AND e.status = 'earned' AND e.earned_at < ? ORDER BY e.earned_at")))
        .bind(practitioner_id)
        .bind(end_of(upto))
        .fetch_all(db.pool())
        .await?)
}

#[derive(Debug, Clone, Deserialize)]
pub struct PayIn {
    pub practitioner_id: String,
    pub upto: String,
    pub method: Method,
    #[serde(default)]
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PaidOut {
    pub payout_no: String,
    pub amount: i64,
    pub lines: i64,
}

pub async fn pay(tx: &mut Tx, clinic_id: &str, p: &PayIn, user_id: &str) -> Result<PaidOut> {
    if p.upto.len() != 10 || p.upto > today() {
        return Err(StoreError::Invalid("Pick a day up to today".into()));
    }
    if matches!(p.method, Method::Credit | Method::Online) {
        return Err(StoreError::Invalid("Pay by cash, UPI, card or bank transfer (cheque)".into()));
    }
    let reference = p.reference.as_deref().map(str::trim).filter(|r| !r.is_empty());
    if p.method.needs_reference() && reference.is_none() {
        return Err(StoreError::Invalid("Enter the payment reference".into()));
    }
    let ids: Vec<(String, i64)> = sqlx::query_as(
        &tx.sql("SELECT id, amount FROM practitioner_earnings WHERE practitioner_id = ? AND status = 'earned' AND earned_at < ? AND deleted_at IS NULL"),
    )
    .bind(&p.practitioner_id)
    .bind(end_of(&p.upto))
    .fetch_all(&mut *tx.tx)
    .await?;
    let amount: i64 = ids.iter().map(|(_, a)| a).sum();
    if amount <= 0 {
        return Err(StoreError::Invalid(if ids.is_empty() {
            "Nothing is owed to this doctor".into()
        } else {
            format!("More was taken back than earned ({}); it comes off a later payout", clinicflow_domain::Paise(-amount))
        }));
    }
    let payout_no = tx.issue_number(numbering::PAYOUT, clinic_id).await?;
    let id = new_id();
    let account = super::accounts::account_for(tx, p.method.as_str()).await?;
    insert(
        tx,
        "payouts",
        &id,
        &[
            ("payout_no", V::T(Some(&payout_no))),
            ("payment_account_id", V::T(Some(&account))),
            ("clinic_id", V::T(Some(clinic_id))),
            ("practitioner_id", V::T(Some(&p.practitioner_id))),
            ("upto", V::T(Some(&p.upto))),
            ("lines", V::N(Some(ids.len() as i64))),
            ("amount", V::N(Some(amount))),
            ("method_code", V::T(Some(p.method.as_str()))),
            ("reference", V::T(reference)),
            ("paid_by", V::T(Some(user_id))),
            ("paid_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    for (eid, _) in &ids {
        update(tx, "practitioner_earnings", eid, &[("status", V::T(Some("paid_out"))), ("payout_id", V::T(Some(&id)))]).await?;
    }
    Ok(PaidOut { payout_no, amount, lines: ids.len() as i64 })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Payout {
    pub id: String,
    pub payout_no: String,
    pub practitioner_id: String,
    pub practitioner_name: Option<String>,
    pub upto: String,
    pub lines: i64,
    pub amount: i64,
    pub method_code: String,
    pub reference: Option<String>,
    pub paid_by_name: Option<String>,
    pub paid_at: i64,
}

const PAYOUT: &str = "SELECT o.id, o.payout_no, o.practitioner_id, d.name AS practitioner_name, o.upto, o.lines, o.amount, o.method_code, o.reference, u.name AS paid_by_name, o.paid_at \
     FROM payouts o LEFT JOIN practitioners d ON d.id = o.practitioner_id LEFT JOIN users u ON u.id = o.paid_by WHERE o.deleted_at IS NULL";

pub async fn payouts(db: &Db) -> Result<Vec<Payout>> {
    Ok(sqlx::query_as(&db.sql(&format!("{PAYOUT} ORDER BY o.paid_at DESC LIMIT 200"))).fetch_all(db.pool()).await?)
}

#[derive(Debug, Clone, Serialize)]
pub struct PayoutDetail {
    #[serde(flatten)]
    pub payout: Payout,
    pub items: Vec<Line>,
}

pub async fn payout(db: &Db, id: &str) -> Result<PayoutDetail> {
    let payout: Payout = sqlx::query_as(&db.sql(&format!("{PAYOUT} AND o.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    let items = sqlx::query_as(&db.sql(&format!("{LINES} AND e.payout_id = ? ORDER BY e.earned_at"))).bind(id).fetch_all(db.pool()).await?;
    Ok(PayoutDetail { payout, items })
}
