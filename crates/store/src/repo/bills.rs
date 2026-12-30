//! Billing back office (mock-up docs/mockups/billing-desk.html, port step 7b; today's docs/billing.md): every bill
//! (void an unpaid one, refund a paid one), who owes what by age (patients, insurance and company accounts, and an
//! account paying its bills), and one day's collections.

use super::billing::{self, PaymentIn};
use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::billing::Method;
use clinicflow_domain::{new_id, numbering};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

// ---------------------------------------------------------------- the list

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BillsQ {
    #[serde(default)]
    pub q: String,
    /// `YYYY-MM-DD`, visit day.
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    /// due | paid | void | refunded (empty: all issued bills).
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BillRow {
    pub id: String,
    pub invoice_no: Option<String>,
    pub visit_date: String,
    pub source_module: String,
    pub status: String,
    pub patient_id: Option<String>,
    pub patient_name: Option<String>,
    pub mrn: Option<String>,
    pub account_name: Option<String>,
    pub total: i64,
    pub amount_paid: i64,
    pub amount_refunded: i64,
    pub balance: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Bills {
    pub rows: Vec<BillRow>,
    pub billed: i64,
    pub received: i64,
    pub due: i64,
}

const ROW: &str = "SELECT i.id, i.invoice_no, i.visit_date, i.source_module, i.status, i.patient_id, \
    TRIM(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')) AS patient_name, p.mrn, a.name AS account_name, \
    i.total, i.amount_paid, i.amount_refunded, i.balance, i.created_at \
    FROM invoices i LEFT JOIN patients p ON p.id = i.patient_id LEFT JOIN credit_accounts a ON a.id = i.credit_account_id";

pub async fn list(db: &Db, f: &BillsQ) -> Result<Bills> {
    let mut sql = format!("{ROW} WHERE i.status <> 'draft' AND i.deleted_at IS NULL");
    let mut args: Vec<String> = Vec::new();
    if let Some(d) = f.from.as_deref().filter(|d| !d.is_empty()) {
        sql.push_str(" AND i.visit_date >= ?");
        args.push(d.into());
    }
    if let Some(d) = f.to.as_deref().filter(|d| !d.is_empty()) {
        sql.push_str(" AND i.visit_date <= ?");
        args.push(d.into());
    }
    match f.status.as_str() {
        "due" => sql.push_str(" AND i.balance > 0 AND i.status IN ('issued', 'partially_paid')"),
        "paid" => sql.push_str(" AND i.status = 'paid'"),
        "void" => sql.push_str(" AND i.status = 'void'"),
        "refunded" => sql.push_str(" AND i.amount_refunded > 0"),
        _ => {}
    }
    let q = f.q.trim().to_lowercase();
    if !q.is_empty() {
        sql.push_str(
            " AND (LOWER(COALESCE(i.invoice_no, '')) LIKE ? OR LOWER(COALESCE(p.mrn, '')) LIKE ? OR LOWER(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')) LIKE ? \
             OR COALESCE(p.phone, '') LIKE ? OR LOWER(COALESCE(a.name, '')) LIKE ?)",
        );
        let like = format!("%{q}%");
        args.extend(std::iter::repeat_n(like, 5));
    }
    sql.push_str(" ORDER BY i.created_at DESC LIMIT 300");
    let sql = db.sql(&sql);
    let mut query = sqlx::query_as::<_, BillRow>(&sql);
    for a in &args {
        query = query.bind(a);
    }
    let rows = query.fetch_all(db.pool()).await?;
    let live = rows.iter().filter(|r| r.status != "void");
    let billed = live.clone().map(|r| r.total).sum();
    let received = live.clone().map(|r| r.amount_paid - r.amount_refunded).sum();
    let due = live.map(|r| r.balance).sum();
    Ok(Bills { rows, billed, received, due })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ItemRow {
    pub description: String,
    pub quantity: i64,
    pub unit_price: i64,
    pub discount: i64,
    pub tax_rate: i64,
    pub tax_amount: i64,
    pub total: i64,
    pub doctor: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PaymentRow {
    pub id: String,
    pub receipt_no: String,
    pub method_code: String,
    pub reference: Option<String>,
    /// On this bill.
    pub amount: i64,
    pub refunded: i64,
    pub paid_at: i64,
    pub collected_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct RefundRow {
    pub refund_no: String,
    pub method_code: String,
    pub amount: i64,
    pub reason: String,
    pub reference: Option<String>,
    pub refunded_by: Option<String>,
    pub refunded_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Bill {
    #[serde(flatten)]
    pub row: BillRow,
    pub subtotal: i64,
    pub discount_total: i64,
    pub tax_total: i64,
    pub rounding: i64,
    pub void_reason: Option<String>,
    pub items: Vec<ItemRow>,
    pub payments: Vec<PaymentRow>,
    pub refunds: Vec<RefundRow>,
    /// Paid and not yet given back.
    pub refundable: i64,
    pub can_void: bool,
    /// Refund requests on this bill; and above what amount one is needed (0 = never).
    pub approvals: Vec<super::approvals::Approval>,
    pub approval_above: i64,
}

pub async fn bill(db: &Db, id: &str) -> Result<Bill> {
    let row: BillRow = sqlx::query_as(&db.sql(&format!("{ROW} WHERE i.id = ? AND i.deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    let (subtotal, discount_total, tax_total, rounding, void_reason): (i64, i64, i64, i64, Option<String>) =
        sqlx::query_as(&db.sql("SELECT subtotal, discount_total, tax_total, rounding, void_reason FROM invoices WHERE id = ?"))
            .bind(id)
            .fetch_one(db.pool())
            .await?;
    let items = sqlx::query_as(&db.sql(
        "SELECT ii.description, ii.quantity, ii.unit_price, ii.discount, ii.tax_rate, ii.tax_amount, ii.total, pr.name AS doctor \
         FROM invoice_items ii LEFT JOIN practitioners pr ON pr.id = ii.practitioner_id WHERE ii.invoice_id = ? AND ii.deleted_at IS NULL ORDER BY ii.sort",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let payments = sqlx::query_as(&db.sql(
        "SELECT p.id, p.receipt_no, p.method_code, p.reference, pa.amount, pa.refunded_amount AS refunded, p.paid_at, u.name AS collected_by \
         FROM payment_allocations pa JOIN payments p ON p.id = pa.payment_id LEFT JOIN users u ON u.id = p.collected_by_user_id \
         WHERE pa.invoice_id = ? AND pa.deleted_at IS NULL ORDER BY p.paid_at",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let refunds = sqlx::query_as(&db.sql(
        "SELECT r.refund_no, r.method_code, r.amount, r.reason, r.reference, u.name AS refunded_by, r.refunded_at \
         FROM refunds r LEFT JOIN users u ON u.id = r.refunded_by WHERE r.invoice_id = ? AND r.deleted_at IS NULL ORDER BY r.refunded_at",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let refundable = if row.source_module == "pharmacy" { 0 } else { row.amount_paid - row.amount_refunded };
    let can_void = row.status != "void" && row.amount_paid == 0 && row.source_module != "pharmacy";
    let approvals = super::approvals::for_bill(db, id).await?;
    let approval_above = super::approvals::limit(db).await?;
    Ok(Bill { row, subtotal, discount_total, tax_total, rounding, void_reason, items, payments, refunds, refundable, can_void, approvals, approval_above })
}

/// One line of a printed bill: medicines carry what the law wants on a pharmacy bill.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PaperLine {
    pub description: String,
    pub quantity: i64,
    pub unit_price: i64,
    pub discount: i64,
    pub tax_rate: i64,
    pub total: i64,
    pub hsn: Option<String>,
    pub batch_no: Option<String>,
    pub expiry: Option<String>,
}

/// A bill to give the patient, with what was paid on it.
#[derive(Debug, Clone, Serialize)]
pub struct Paper {
    pub letterhead: super::clinical::Letterhead,
    pub gstin: Option<String>,
    pub doctor: Option<String>,
    /// A walk-in customer without a patient record.
    pub customer: Option<String>,
    pub issued_at: i64,
    pub lines: Vec<PaperLine>,
    pub bill: Bill,
}

/// `counter`: only today's bills, for someone at a counter who does not see the bills page.
pub async fn paper(db: &Db, id: &str, module: Option<&str>, counter: bool) -> Result<Paper> {
    let bill = bill(db, id).await?;
    let other = module.is_some_and(|m| m != bill.row.source_module);
    if bill.row.status == "draft" || other || (counter && bill.row.visit_date != today() && crate::day_of(bill.row.created_at) != today()) {
        return Err(StoreError::NotFound);
    }
    let (clinic, issued_at, doctor): (String, Option<i64>, Option<String>) = sqlx::query_as(&db.sql(
        "SELECT i.clinic_id, i.issued_at, d.name FROM invoices i LEFT JOIN encounters e ON e.id = i.encounter_id LEFT JOIN practitioners d ON d.id = e.practitioner_id WHERE i.id = ?",
    ))
    .bind(id)
    .fetch_one(db.pool())
    .await?;
    let lines = sqlx::query_as(&db.sql(
        "SELECT ii.description, ii.quantity, ii.unit_price, ii.discount, ii.tax_rate, ii.total, m.hsn_code AS hsn, b.batch_no, b.expiry_date AS expiry \
         FROM invoice_items ii LEFT JOIN medicines m ON m.id = ii.medicine_id LEFT JOIN stock_batches b ON b.id = ii.batch_id \
         WHERE ii.invoice_id = ? AND ii.deleted_at IS NULL ORDER BY ii.sort, ii.id",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let customer: Option<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT customer_name FROM sales WHERE invoice_id = ? AND deleted_at IS NULL")).bind(id).fetch_optional(db.pool()).await?;
    let gstin = super::admin::organisation(db).await?.gstin.filter(|g| !g.trim().is_empty());
    let letterhead = super::clinical::clinic_head(db, &clinic).await?;
    Ok(Paper { letterhead, gstin, doctor, customer: customer.flatten(), issued_at: issued_at.unwrap_or(bill.row.created_at), lines, bill })
}

// ---------------------------------------------------------------- void and refund

pub async fn void(tx: &mut Tx, id: &str, reason: &str) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the bill is void".into()));
    }
    let (status, paid, module): (String, i64, String) =
        sqlx::query_as(&tx.sql("SELECT status, amount_paid, source_module FROM invoices WHERE id = ? AND deleted_at IS NULL"))
            .bind(id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or(StoreError::NotFound)?;
    if module == "pharmacy" {
        return Err(StoreError::Invalid("Pharmacy bills are undone by returning the medicines at the pharmacy".into()));
    }
    if status == "void" {
        return Err(StoreError::Conflict("This bill is already void".into()));
    }
    if status == "draft" || paid > 0 {
        return Err(StoreError::Invalid("Only a bill with nothing paid can be void. Refund the payment instead.".into()));
    }
    let now = now_ms();
    update(
        tx,
        "invoices",
        id,
        &[("status", V::T(Some("void"))), ("balance", V::N(Some(0))), ("voided_at", V::N(Some(now))), ("void_reason", V::T(Some(reason)))],
    )
    .await?;
    // Tests and scans on it that nobody has begun are not waited for any more.
    let labs: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM lab_orders WHERE invoice_id = ? AND status = 'registered' AND deleted_at IS NULL"))
        .bind(id)
        .fetch_all(&mut *tx.tx)
        .await?;
    for l in labs {
        super::lab::cancel_in(tx, &l, reason).await?;
    }
    let scans: Vec<String> = sqlx::query_scalar(&tx.sql(
        "SELECT e.id FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id WHERE o.invoice_id = ? AND e.status IN ('to_book', 'booked') AND e.deleted_at IS NULL",
    ))
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    for s in scans {
        super::radiology::cancel_in(tx, &s, reason).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct RefundIn {
    pub amount: i64,
    pub method: Method,
    pub reason: String,
    #[serde(default)]
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Refunded {
    pub refund_no: String,
    pub amount: i64,
    pub status: String,
}

/// Give money back on a paid bill, from its newest payments first. A bill with everything given back is Refunded.
pub async fn refund(tx: &mut Tx, id: &str, r: &RefundIn, user_id: &str) -> Result<Refunded> {
    refund_bill(tx, id, r, user_id, false).await
}

/// `returning_goods`: a pharmacy sale return gives money back on a pharmacy bill.
pub(crate) async fn refund_bill(tx: &mut Tx, id: &str, r: &RefundIn, user_id: &str, returning_goods: bool) -> Result<Refunded> {
    let reason = r.reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the money is given back".into()));
    }
    if r.method == Method::Credit {
        return Err(StoreError::Invalid("Refund by cash, UPI, card or bank".into()));
    }
    let (clinic_id, patient_id, paid, refunded, module, balance): (String, Option<String>, i64, i64, String, i64) = sqlx::query_as(
        &tx.sql("SELECT clinic_id, patient_id, amount_paid, amount_refunded, source_module, balance FROM invoices WHERE id = ? AND deleted_at IS NULL"),
    )
    .bind(id)
    .fetch_optional(&mut *tx.tx)
    .await?
    .ok_or(StoreError::NotFound)?;
    if module == "pharmacy" && !returning_goods {
        return Err(StoreError::Invalid("Pharmacy bills are refunded by returning the medicines at the pharmacy".into()));
    }
    if r.amount <= 0 {
        return Err(StoreError::Invalid("Give the amount to give back".into()));
    }
    if r.amount > paid - refunded {
        return Err(StoreError::Invalid(format!("Only {} was paid on this bill and not yet given back", clinicflow_domain::Paise(paid - refunded))));
    }
    let allocations: Vec<(String, String, i64, i64)> = sqlx::query_as(&tx.sql(
        "SELECT pa.id, pa.payment_id, pa.amount, pa.refunded_amount FROM payment_allocations pa JOIN payments p ON p.id = pa.payment_id \
         WHERE pa.invoice_id = ? AND pa.deleted_at IS NULL AND pa.amount > pa.refunded_amount ORDER BY p.paid_at DESC, pa.id DESC",
    ))
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let refund_no = tx.issue_number(numbering::REFUND, &clinic_id).await?;
    let mut left = r.amount;
    let mut first_payment = None;
    for (aid, pid, amount, done) in allocations {
        if left == 0 {
            break;
        }
        let take = left.min(amount - done);
        left -= take;
        first_payment.get_or_insert(pid.clone());
        update(tx, "payment_allocations", &aid, &[("refunded_amount", V::N(Some(done + take)))]).await?;
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(
            &tx.sql("UPDATE payments SET amount_refunded = amount_refunded + ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"),
        )
        .bind(take)
        .bind(hlc)
        .bind(dev)
        .bind(&pid)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("payments", &pid, "update", &json!({"refunded_more": take})).await?;
    }
    if left > 0 {
        return Err(StoreError::Conflict("The payments on this bill changed. Try again.".into()));
    }
    let all_back = refunded + r.amount == paid && balance == 0;
    let status = if all_back {
        "refunded"
    } else if balance > 0 {
        "partially_paid"
    } else {
        "paid"
    };
    update(tx, "invoices", id, &[("amount_refunded", V::N(Some(refunded + r.amount))), ("status", V::T(Some(status)))]).await?;
    let refund_id = new_id();
    let drawer = if r.method == Method::Cash { super::cash::drawer_for(tx, user_id, &clinic_id).await? } else { None };
    let account = super::accounts::account_for(tx, r.method.as_str()).await?;
    insert(
        tx,
        "refunds",
        &refund_id,
        &[
            ("cash_shift_id", V::T(drawer.as_deref())),
            ("payment_account_id", V::T(Some(&account))),
            ("refund_no", V::T(Some(&refund_no))),
            ("clinic_id", V::T(Some(&clinic_id))),
            ("invoice_id", V::T(Some(id))),
            ("payment_id", V::T(first_payment.as_deref())),
            ("patient_id", V::T(patient_id.as_deref())),
            ("method_code", V::T(Some(r.method.as_str()))),
            ("amount", V::N(Some(r.amount))),
            ("reason", V::T(Some(reason))),
            ("reference", V::T(r.reference.as_deref().map(str::trim).filter(|s| !s.is_empty()))),
            ("refunded_by", V::T(Some(user_id))),
            ("refunded_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    super::payouts::take_back(tx, id, &refund_id, refunded + r.amount).await?;
    if let Some(p) = &patient_id {
        super::patient_messages::tell(
            tx,
            super::patient_messages::Tell {
                event: "payment.refunded",
                patient_id: p,
                clinic_id: Some(&clinic_id),
                detail: format!("{} (refund {refund_no})", clinicflow_domain::Paise(r.amount)),
                key: refund_no.clone(),
            },
        )
        .await?;
    }
    Ok(Refunded { refund_no, amount: r.amount, status: status.into() })
}

// ---------------------------------------------------------------- who owes what

#[derive(Debug, Clone, Serialize)]
pub struct Owed {
    pub id: String,
    pub name: String,
    pub detail: Option<String>,
    pub bills: i64,
    /// 0–30, 31–60, 61–90, over 90 days.
    pub ageing: [i64; 4],
    pub owed: i64,
    /// Patients only: can be reminded by message, and when that last went out.
    pub has_phone: bool,
    pub reminded_at: Option<i64>,
    pub reminded_today: bool,
    /// Why the newest reminder did not go out.
    pub not_sent: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outstanding {
    pub rows: Vec<Owed>,
    pub patients_total: i64,
    pub accounts_total: i64,
}

fn bucket(day: &str, today: &str) -> usize {
    match (crate::db::day_ms(today) - crate::db::day_ms(day)) / 86_400_000 {
        ..=30 => 0,
        31..=60 => 1,
        61..=90 => 2,
        _ => 3,
    }
}

/// `kind`: patients (by visit day) or accounts (by due date).
pub async fn outstanding(db: &Db, kind: &str) -> Result<Outstanding> {
    type R = (String, String, Option<String>, String, i64, Option<String>, Option<String>);
    let open = "i.balance > 0 AND i.status IN ('issued', 'partially_paid') AND i.deleted_at IS NULL";
    let patients: Vec<R> = sqlx::query_as(&db.sql(&format!(
        "SELECT p.id, TRIM(COALESCE(p.given_name, '') || ' ' || COALESCE(p.family_name, '')), p.mrn || ' · ' || COALESCE(p.phone, ''), i.visit_date, i.balance, CAST(NULL AS TEXT), p.phone_e164 \
         FROM invoices i JOIN patients p ON p.id = i.patient_id WHERE {open} AND i.credit_account_id IS NULL"
    )))
    .fetch_all(db.pool())
    .await?;
    let accounts: Vec<R> = sqlx::query_as(&db.sql(&format!(
        "SELECT a.id, a.name, a.type, i.visit_date, i.balance, i.due_date, CAST(NULL AS TEXT) FROM invoices i JOIN credit_accounts a ON a.id = i.credit_account_id WHERE {open}"
    )))
    .fetch_all(db.pool())
    .await?;
    let patients_total = patients.iter().map(|r| r.4).sum();
    let accounts_total = accounts.iter().map(|r| r.4).sum();
    let t = today();
    let mut by: BTreeMap<String, Owed> = BTreeMap::new();
    // When each patient was last reminded, and why the newest try did not go out.
    let mut reminded: BTreeMap<String, (Option<i64>, Option<String>)> = BTreeMap::new();
    let tries: Vec<(String, i64, String, Option<String>)> = sqlx::query_as(
        &db.sql("SELECT patient_id, created_at, status, error FROM patient_messages WHERE event = ? AND deleted_at IS NULL ORDER BY created_at, id"),
    )
    .bind(DUES)
    .fetch_all(db.pool())
    .await?;
    for (patient, at, status, error) in tries {
        let r = reminded.entry(patient).or_default();
        if status == "queued" || status == "sent" {
            *r = (Some(at), None);
        } else {
            r.1 = Some(error.unwrap_or_else(|| "it failed".into()));
        }
    }
    let midnight = crate::db::day_ms(&t);
    for (id, name, detail, visit, balance, due, phone) in if kind == "accounts" { accounts } else { patients } {
        let o = by.entry(id.clone()).or_insert_with(|| {
            let (reminded_at, not_sent) = reminded.get(&id).cloned().unwrap_or_default();
            let reminded_today = reminded_at.is_some_and(|at| at >= midnight);
            Owed { id, name, detail, bills: 0, ageing: [0; 4], owed: 0, has_phone: phone.is_some(), reminded_at, reminded_today, not_sent }
        });
        o.bills += 1;
        o.owed += balance;
        // Accounts age from the due date: a bill not yet due is in the first bucket.
        let from = due.filter(|d| d.as_str() < t.as_str()).unwrap_or(visit);
        o.ageing[bucket(&from, &t)] += balance;
    }
    let mut rows: Vec<Owed> = by.into_values().collect();
    rows.sort_by(|a, b| b.owed.cmp(&a.owed).then(a.name.cmp(&b.name)));
    Ok(Outstanding { rows, patients_total, accounts_total })
}

const DUES: &str = "billing.dues_reminder";

/// Remind a patient of what they still owe (their own bills, not an insurer's), at most once a day. A message that
/// could not go out does not count. Returns the amount.
pub async fn remind_dues(db: &Db, patient_id: &str) -> Result<i64> {
    let mut tx = db.begin().await?;
    let q = tx.sql("SELECT phone_e164 FROM patients WHERE id = ? AND deleted_at IS NULL");
    let phone: Option<String> = sqlx::query_scalar(&q).bind(patient_id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    if phone.is_none() {
        return Err(StoreError::Invalid("This patient has no phone number".into()));
    }
    if !super::patient_messages::is_on(&mut tx, DUES).await? {
        return Err(StoreError::Invalid("Payment reminders are switched off in Settings, Patient messages".into()));
    }
    let q = tx.sql(
        "SELECT balance, clinic_id FROM invoices WHERE patient_id = ? AND credit_account_id IS NULL AND balance > 0 AND status IN ('issued', 'partially_paid') \
         AND deleted_at IS NULL ORDER BY visit_date DESC, created_at DESC",
    );
    let open: Vec<(i64, String)> = sqlx::query_as(&q).bind(patient_id).fetch_all(&mut *tx.tx).await?;
    let Some((_, clinic)) = open.first() else {
        return Err(StoreError::Conflict("This patient owes nothing now".into()));
    };
    let owed: i64 = open.iter().map(|b| b.0).sum();
    let q = tx.sql("SELECT status FROM patient_messages WHERE patient_id = ? AND event = ? AND created_at >= ? AND deleted_at IS NULL");
    let today_sent: Vec<String> = sqlx::query_scalar(&q).bind(patient_id).bind(DUES).bind(crate::db::day_ms(&today())).fetch_all(&mut *tx.tx).await?;
    if today_sent.iter().any(|s| s == "queued" || s == "sent") {
        return Err(StoreError::Conflict("Already reminded today".into()));
    }
    let on = if open.len() > 1 { format!(" on {} bills", open.len()) } else { String::new() };
    let t = super::patient_messages::Tell {
        event: DUES,
        patient_id,
        clinic_id: Some(clinic),
        detail: format!("{}{on}", clinicflow_domain::Paise(owed)),
        // The same key for two presses at once; a new one after a try that failed.
        key: format!("{patient_id}:{}:{}", today(), today_sent.len()),
    };
    super::patient_messages::tell(&mut tx, t).await?;
    tx.commit().await?;
    Ok(owed)
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountBills {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub credit_limit: i64,
    pub credit_days: i64,
    pub owed: i64,
    pub bills: Vec<BillRow>,
}

pub async fn account(db: &Db, id: &str) -> Result<AccountBills> {
    let (name, kind, credit_limit, credit_days): (String, String, i64, i64) =
        sqlx::query_as(&db.sql("SELECT name, type, credit_limit, credit_days FROM credit_accounts WHERE id = ? AND deleted_at IS NULL"))
            .bind(id)
            .fetch_optional(db.pool())
            .await?
            .ok_or(StoreError::NotFound)?;
    let bills: Vec<BillRow> = sqlx::query_as(&db.sql(&format!(
        "{ROW} WHERE i.credit_account_id = ? AND i.balance > 0 AND i.status IN ('issued', 'partially_paid') AND i.deleted_at IS NULL ORDER BY i.visit_date, i.created_at"
    )))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let owed = bills.iter().map(|b| b.balance).sum();
    Ok(AccountBills { id: id.into(), name, kind, credit_limit, credit_days, owed, bills })
}

/// An insurance or company account pays: its oldest bills first.
pub async fn settle(tx: &mut Tx, account_id: &str, clinic_id: &str, p: &PaymentIn, user_id: &str) -> Result<String> {
    let ids: Vec<String> = sqlx::query_scalar(&tx.sql(
        "SELECT id FROM invoices WHERE credit_account_id = ? AND balance > 0 AND status IN ('issued', 'partially_paid') AND deleted_at IS NULL ORDER BY visit_date, created_at",
    ))
    .bind(account_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    if ids.is_empty() {
        return Err(StoreError::Invalid("This account owes nothing".into()));
    }
    if p.amount.is_none_or(|a| a <= 0) {
        return Err(StoreError::Invalid("Give the amount received".into()));
    }
    let paid = billing::pay(tx, clinic_id, None, &ids, false, p, user_id, "billing").await?;
    let pid: String = sqlx::query_scalar(&tx.sql("SELECT id FROM payments WHERE receipt_no = ?")).bind(&paid.receipt_no).fetch_one(&mut *tx.tx).await?;
    update(tx, "payments", &pid, &[("credit_account_id", V::T(Some(account_id)))]).await?;
    Ok(paid.receipt_no)
}

/// Take the rest (or a part of it) of one bill.
pub async fn collect(tx: &mut Tx, id: &str, p: &PaymentIn, user_id: &str) -> Result<billing::Paid> {
    let q = tx.sql("SELECT clinic_id, patient_id, credit_account_id, status, balance FROM invoices WHERE id = ? AND deleted_at IS NULL");
    type Row = (String, Option<String>, Option<String>, String, i64);
    let bill: Option<Row> = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
    let (clinic, patient, account, status, balance) = bill.ok_or(StoreError::NotFound)?;
    if account.is_some() {
        return Err(StoreError::Invalid("An insurance or company account pays this bill. Record it under Owed".into()));
    }
    if !matches!(status.as_str(), "issued" | "partially_paid") || balance <= 0 {
        return Err(StoreError::Conflict("Nothing is due on this bill".into()));
    }
    let paid = billing::pay(tx, &clinic, patient.as_deref(), &[id.to_owned()], false, p, user_id, "billing").await?;
    if let Some(patient) = &patient {
        billing::queue_receipt(tx, patient, &paid.receipt_no, paid.amount).await?;
    }
    Ok(paid)
}

// ---------------------------------------------------------------- one day's money

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub key: String,
    pub label: String,
    pub amount: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Collections {
    pub day: String,
    pub received: i64,
    pub refunded: i64,
    pub net: i64,
    pub billed: i64,
    pub bills: i64,
    /// Cash received − cash given back.
    pub cash_in_hand: i64,
    /// Kept by the bank and the payment gateway (Settings › Online payment).
    pub fees: i64,
    pub by_method: Vec<Line>,
    pub by_department: Vec<Line>,
    pub by_staff: Vec<Line>,
    pub refunds: Vec<RefundRow>,
}

fn method_label(m: &str) -> String {
    match m {
        "cash" => "Cash",
        "upi" => "UPI",
        "card" => "Card",
        "bank" => "Bank transfer",
        "online" => "Online",
        other => other,
    }
    .to_string()
}

pub fn module_label(m: &str) -> String {
    match m {
        "reception" | "doctor" | "visit" => "Doctor",
        "laboratory" | "lab" => "Lab",
        "radiology" => "Scans",
        "pharmacy" => "Pharmacy",
        "booking" => "Booking",
        "billing" => "Billing desk",
        other => other,
    }
    .to_string()
}

fn lines(m: BTreeMap<String, (String, i64)>) -> Vec<Line> {
    let mut v: Vec<Line> = m.into_iter().map(|(key, (label, amount))| Line { key, label, amount }).collect();
    v.sort_by_key(|l| std::cmp::Reverse(l.amount));
    v
}

pub async fn collections(db: &Db, day: &str) -> Result<Collections> {
    let start = crate::db::day_ms(day);
    if start == 0 {
        return Err(StoreError::Invalid("Pick a day".into()));
    }
    let end = start + 86_400_000;
    // method, amount, department, collector id and name
    type Pay = (String, i64, String, Option<String>, Option<String>);
    let pays: Vec<Pay> = sqlx::query_as(&db.sql(
        "SELECT p.method_code, p.amount, p.source_module, p.collected_by_user_id, u.name FROM payments p LEFT JOIN users u ON u.id = p.collected_by_user_id \
         WHERE p.paid_at >= ? AND p.paid_at < ? AND p.status = 'completed' AND p.deleted_at IS NULL",
    ))
    .bind(start)
    .bind(end)
    .fetch_all(db.pool())
    .await?;
    let refunds: Vec<RefundRow> = sqlx::query_as(&db.sql(
        "SELECT r.refund_no, r.method_code, r.amount, r.reason, r.reference, u.name AS refunded_by, r.refunded_at \
         FROM refunds r LEFT JOIN users u ON u.id = r.refunded_by WHERE r.refunded_at >= ? AND r.refunded_at < ? AND r.deleted_at IS NULL ORDER BY r.refunded_at",
    ))
    .bind(start)
    .bind(end)
    .fetch_all(db.pool())
    .await?;
    let (billed, bills): (i64, i64) = sqlx::query_as(&db.sql(
        "SELECT CAST(COALESCE(SUM(total), 0) AS BIGINT), CAST(COUNT(*) AS BIGINT) FROM invoices WHERE visit_date = ? AND status NOT IN ('draft', 'void') AND deleted_at IS NULL",
    ))
    .bind(day)
    .fetch_one(db.pool())
    .await?;
    let (mut method, mut dept, mut staff) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let mut received = 0;
    for (m, amount, module, uid, uname) in &pays {
        received += amount;
        method.entry(m.clone()).or_insert_with(|| (method_label(m), 0)).1 += amount;
        let label = module_label(module);
        dept.entry(label.clone()).or_insert_with(|| (label, 0)).1 += amount;
        staff
            .entry(uid.clone().unwrap_or_default())
            .or_insert_with(|| (uname.clone().unwrap_or_else(|| if uid.is_none() { "Paid online" } else { "—" }.into()), 0))
            .1 += amount;
    }
    let fees: i64 = sqlx::query_scalar(&db.sql(
        "SELECT CAST(COALESCE(SUM(charge_amount), 0) AS BIGINT) FROM payments WHERE paid_at >= ? AND paid_at < ? AND status = 'completed' AND deleted_at IS NULL",
    ))
    .bind(start)
    .bind(end)
    .fetch_one(db.pool())
    .await?;
    let refunded: i64 = refunds.iter().map(|r| r.amount).sum();
    for r in &refunds {
        method.entry(r.method_code.clone()).or_insert_with(|| (method_label(&r.method_code), 0)).1 -= r.amount;
    }
    let cash_in = pays.iter().filter(|p| p.0 == "cash").map(|p| p.1).sum::<i64>();
    let cash_out = refunds.iter().filter(|r| r.method_code == "cash").map(|r| r.amount).sum::<i64>();
    Ok(Collections {
        day: day.into(),
        received,
        refunded,
        net: received - refunded,
        billed,
        bills,
        cash_in_hand: cash_in - cash_out,
        fees,
        by_method: lines(method),
        by_department: lines(dept),
        by_staff: lines(staff),
        refunds,
    })
}
