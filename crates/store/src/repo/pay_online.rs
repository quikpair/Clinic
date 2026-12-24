//! Paying bills online (today's OnlinePayments, port step 9h; mock-up docs/mockups/online-payments.html). A request asks
//! the clinic's own gateway account for the amount due on some bills, as a link or a UPI QR. Once the gateway says it is
//! paid, however often and from however many places that is heard, one ordinary payment and receipt is made.

use super::billing::{self, PaymentIn};
use super::notifications::notify_clinic;
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::billing::{Line, Method};
use clinicflow_domain::roles::Role;
use clinicflow_domain::{Paise, new_id};
use serde::Serialize;
use serde_json::json;

const MINUTE: i64 = 60_000;
/// Money can still arrive for a moment after the gateway's own deadline.
const GRACE: i64 = 10 * MINUTE;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Account {
    pub key_id: String,
    pub secret_sealed: String,
    pub webhook_sealed: Option<String>,
}

pub async fn account(db: &Db) -> Result<Option<Account>> {
    Ok(sqlx::query_as("SELECT key_id, secret_sealed, webhook_sealed FROM payment_gateway WHERE id = 'razorpay'").fetch_optional(db.pool()).await?)
}

pub async fn save_account(db: &Db, key_id: &str, secret_sealed: &str) -> Result<()> {
    let q = db.sql(
        "INSERT INTO payment_gateway (id, key_id, secret_sealed, changed_at) VALUES ('razorpay', ?, ?, ?) \
         ON CONFLICT (id) DO UPDATE SET key_id = excluded.key_id, secret_sealed = excluded.secret_sealed, changed_at = excluded.changed_at",
    );
    sqlx::query(&q).bind(key_id).bind(secret_sealed).bind(now_ms()).execute(db.pool()).await?;
    Ok(())
}

pub async fn save_webhook(db: &Db, sealed: &str) -> Result<()> {
    let q = db.sql("UPDATE payment_gateway SET webhook_sealed = ?, changed_at = ? WHERE id = 'razorpay'");
    if sqlx::query(&q).bind(sealed).bind(now_ms()).execute(db.pool()).await?.rows_affected() == 0 {
        return Err(StoreError::Invalid("Connect Razorpay first".into()));
    }
    Ok(())
}

/// Forget the keys. Refused while patients still hold links that can be paid: nobody would hear of the money.
pub async fn forget_account(db: &Db) -> Result<()> {
    let open: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM payment_requests WHERE status = 'created'").fetch_one(db.pool()).await?;
    if open > 0 {
        return Err(StoreError::Conflict(format!("{open} payment link(s) can still be paid. Cancel them or wait until they end.")));
    }
    sqlx::query("DELETE FROM payment_gateway WHERE id = 'razorpay'").execute(db.pool()).await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Request {
    pub id: String,
    pub kind: String,
    #[serde(skip)]
    pub invoice_ids: String,
    #[serde(skip)]
    pub first_invoice_id: String,
    /// The fee included.
    pub amount: i64,
    /// Of it, the fee the patient pays for paying online.
    pub fee: i64,
    pub status: String,
    #[serde(skip)]
    pub external_id: Option<String>,
    pub url: Option<String>,
    pub image_url: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
    #[serde(skip)]
    pub checked_at: Option<i64>,
    pub receipt_no: Option<String>,
    pub excess: i64,
}

const COLS: &str = "SELECT id, kind, invoice_ids, first_invoice_id, amount, fee, status, external_id, url, image_url, created_at, expires_at, checked_at, receipt_no, excess FROM payment_requests";

impl Request {
    pub fn bills(&self) -> Vec<String> {
        serde_json::from_str(&self.invoice_ids).unwrap_or_default()
    }
}

pub async fn get(db: &Db, id: &str) -> Result<Request> {
    sqlx::query_as(&db.sql(&format!("{COLS} WHERE id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

pub async fn by_external(db: &Db, external_id: &str) -> Result<Option<Request>> {
    Ok(sqlx::query_as(&db.sql(&format!("{COLS} WHERE external_id = ?"))).bind(external_id).fetch_optional(db.pool()).await?)
}

/// The requests that include a bill, newest first.
pub async fn of_bill(db: &Db, invoice_id: &str) -> Result<Vec<Request>> {
    let q = db.sql(&format!("{COLS} WHERE invoice_ids LIKE ? AND status NOT IN ('creating', 'failed') ORDER BY created_at DESC LIMIT 10"));
    Ok(sqlx::query_as(&q).bind(format!("%\"{invoice_id}\"%")).fetch_all(db.pool()).await?)
}

/// A bill still to be paid by the patient.
#[derive(sqlx::FromRow)]
struct Open {
    id: String,
    invoice_no: Option<String>,
    clinic_id: String,
    clinic: Option<String>,
    patient_id: Option<String>,
    patient: Option<String>,
    phone: Option<String>,
    source_module: String,
    balance: i64,
}

fn open_bills(n: usize) -> String {
    format!(
        "SELECT i.id, i.invoice_no, i.clinic_id, c.name AS clinic, i.patient_id, p.full_name AS patient, p.phone_e164 AS phone, i.source_module, i.balance \
         FROM invoices i LEFT JOIN clinics c ON c.id = i.clinic_id LEFT JOIN patients p ON p.id = i.patient_id \
         WHERE i.id IN ({}) AND i.balance > 0 AND i.credit_account_id IS NULL AND i.status IN ('issued', 'partially_paid') AND i.deleted_at IS NULL \
         ORDER BY i.visit_date, i.created_at, i.id",
        vec!["?"; n].join(", ")
    )
}

/// Unpaid bills of a patient that are theirs to pay.
pub async fn dues_of(db: &Db, patient_id: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT id FROM invoices WHERE patient_id = ? AND balance > 0 AND credit_account_id IS NULL AND status IN ('issued', 'partially_paid') AND deleted_at IS NULL \
         ORDER BY visit_date, created_at, id LIMIT 50",
    ))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?)
}

/// What is due on one bill.
pub async fn bill_due(db: &Db, id: &str) -> Result<i64> {
    let q = db.sql("SELECT balance FROM invoices WHERE id = ?");
    Ok(sqlx::query_scalar(&q).bind(id).fetch_optional(db.pool()).await?.unwrap_or(0))
}

/// What a patient can pay now.
pub async fn due_of(db: &Db, patient_id: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM invoices WHERE patient_id = ? AND balance > 0 AND credit_account_id IS NULL \
         AND status IN ('issued', 'partially_paid') AND deleted_at IS NULL",
    ))
    .bind(patient_id)
    .fetch_one(db.pool())
    .await?)
}

/// The fee a patient pays on top when paying this much by a link, in whole rupees like every bill.
pub async fn patient_fee(db: &Db, amount: i64) -> Result<i64> {
    let f = billing::fees(db).await?;
    Ok(if f.patient_pays_online { (f.online.on(amount) + 50) / 100 * 100 } else { 0 })
}

async fn fee_bill(tx: &mut Tx, clinic_id: &str, patient_id: Option<&str>, fee: i64) -> Result<String> {
    let h = billing::Header { source_module: "billing", clinic_id, patient_id, encounter_id: None, credit_account_id: None, discount_pct: 0, user_id: "" };
    let line = billing::LineIn {
        line: Line { name: "Online payment fee".into(), unit_price: Paise(fee), qty: 1, gst_pct: 0, price_includes_gst: true },
        service_id: None,
        medicine_id: None,
        batch_id: None,
        practitioner_id: None,
        health_package_id: None,
    };
    Ok(billing::issue_invoice(tx, None, &h, &[line]).await?.0)
}

/// What the gateway is asked for.
#[derive(Debug, Clone)]
pub struct Ask {
    pub request_id: String,
    pub kind: String,
    pub amount: i64,
    pub description: String,
    pub clinic: String,
    pub patient: Option<String>,
    pub phone: Option<String>,
    pub expires_at: i64,
}

pub enum Begun {
    /// The same bills for the same amount were asked for a moment ago, and that can still be paid.
    Again(Request),
    New(Ask),
}

/// Less than everything due, and the link's own end: for money asked with a booking.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub amount: i64,
    pub until: i64,
}

/// Write the request down before the gateway is asked. `user_id`: None when the patient pays in the portal.
pub async fn begin(db: &Db, bills: &[String], kind: &str, user_id: Option<&str>, part: Option<Part>) -> Result<Begun> {
    if bills.is_empty() || bills.len() > 50 {
        return Err(StoreError::Invalid("Choose the bills to pay".into()));
    }
    let q = db.sql(&open_bills(bills.len()));
    let mut q = sqlx::query_as::<_, Open>(&q);
    for b in bills {
        q = q.bind(b);
    }
    let open: Vec<Open> = q.fetch_all(db.pool()).await?;
    let Some(first) = open.first() else {
        return Err(StoreError::Conflict("Nothing is due on this bill".into()));
    };
    if open.iter().any(|o| o.patient_id != first.patient_id) {
        return Err(StoreError::Invalid("These bills are of different patients".into()));
    }
    let due: i64 = open.iter().map(|o| o.balance).sum();
    let amount = part.map_or(due, |p| p.amount.min(due));
    if amount < 100 {
        return Err(StoreError::Invalid("Less than ₹1 cannot be paid online".into()));
    }
    let fee = if kind == "link" { patient_fee(db, amount).await? } else { 0 };
    let amount = amount + fee;
    let now = now_ms();
    let ids = json!(open.iter().map(|o| &o.id).collect::<Vec<_>>()).to_string();
    let same = db.sql(&format!("{COLS} WHERE first_invoice_id = ? AND invoice_ids = ? AND kind = ? AND amount = ? AND status = 'created' AND expires_at > ? ORDER BY created_at DESC LIMIT 1"));
    let same: Option<Request> =
        sqlx::query_as(&same).bind(&first.id).bind(&ids).bind(kind).bind(amount).bind(now + 5 * MINUTE).fetch_optional(db.pool()).await?;
    if let Some(r) = same {
        return Ok(Begun::Again(r));
    }
    let ends = match (kind, user_id) {
        ("upi_qr", _) => 20 * MINUTE,
        ("link", None) => 30 * MINUTE,
        ("link", Some(_)) => 3 * 24 * 60 * MINUTE,
        _ => return Err(StoreError::Invalid("Choose a link or a QR code".into())),
    };
    let ask = Ask {
        request_id: new_id(),
        kind: kind.into(),
        amount,
        description: match open.len() {
            1 => format!("Bill {}", first.invoice_no.clone().unwrap_or_default()),
            n => format!("{n} bills"),
        },
        clinic: first.clinic.clone().unwrap_or_else(|| "Clinic".into()),
        patient: first.patient.clone(),
        phone: first.phone.clone(),
        expires_at: part.map_or(now + ends, |p| p.until),
    };
    let q = db.sql(
        "INSERT INTO payment_requests (id, kind, invoice_ids, first_invoice_id, amount, fee, status, created_by_user_id, created_at, expires_at, excess) \
         VALUES (?, ?, ?, ?, ?, ?, 'creating', ?, ?, ?, 0)",
    );
    sqlx::query(&q)
        .bind(&ask.request_id)
        .bind(kind)
        .bind(ids)
        .bind(&first.id)
        .bind(amount)
        .bind(fee)
        .bind(user_id)
        .bind(now)
        .bind(ask.expires_at)
        .execute(db.pool())
        .await?;
    Ok(Begun::New(ask))
}

/// The gateway made the link or QR.
pub async fn made(db: &Db, id: &str, external_id: &str, url: Option<&str>, image_url: Option<&str>) -> Result<()> {
    let q = db.sql("UPDATE payment_requests SET status = 'created', external_id = ?, url = ?, image_url = ?, checked_at = ? WHERE id = ?");
    sqlx::query(&q).bind(external_id).bind(url).bind(image_url).bind(now_ms()).bind(id).execute(db.pool()).await?;
    Ok(())
}

/// It ended without money (`expired`, `cancelled`), or never began (`failed`).
pub async fn close(db: &Db, id: &str, status: &str) -> Result<()> {
    let q = db.sql("UPDATE payment_requests SET status = ? WHERE id = ? AND status IN ('creating', 'created')");
    sqlx::query(&q).bind(status).bind(id).execute(db.pool()).await?;
    Ok(())
}

/// May the gateway be asked about this one now? Not more often than every few seconds, by whoever asks.
pub async fn may_check(db: &Db, id: &str) -> Result<bool> {
    let now = now_ms();
    let q = db.sql("UPDATE payment_requests SET checked_at = ? WHERE id = ? AND status = 'created' AND (checked_at IS NULL OR checked_at <= ?)");
    Ok(sqlx::query(&q).bind(now).bind(id).bind(now - 4_000).execute(db.pool()).await?.rows_affected() > 0)
}

/// Requests to ask the gateway about, those not asked about for longest first.
pub async fn open_requests(db: &Db) -> Result<Vec<Request>> {
    Ok(sqlx::query_as(&db.sql(&format!("{COLS} WHERE status = 'created' ORDER BY checked_at LIMIT 25"))).fetch_all(db.pool()).await?)
}

pub fn over(r: &Request) -> bool {
    r.expires_at + GRACE < now_ms()
}

/// Is anything still due on its bills?
pub async fn still_due(db: &Db, r: &Request) -> Result<bool> {
    let ids = r.bills();
    let q = db.sql(&open_bills(ids.len().max(1)));
    let mut q = sqlx::query_as::<_, Open>(&q);
    for b in &ids {
        q = q.bind(b);
    }
    Ok(!ids.is_empty() && !q.fetch_all(db.pool()).await?.is_empty())
}

/// The gateway has the money: one payment and receipt on the bills, up to what is still due. False: already written.
pub async fn settle(db: &Db, id: &str, gateway_payment_id: &str, amount: i64) -> Result<bool> {
    if amount <= 0 {
        return Err(StoreError::Invalid("The gateway gave no amount".into()));
    }
    let r = get(db, id).await?;
    let mut tx = db.begin().await?;
    // Whoever changes the row first writes the payment. A link that ended here may still have been paid just before.
    let q = tx.sql("UPDATE payment_requests SET status = 'paid', paid_at = ?, gateway_payment_id = ? WHERE id = ? AND status <> 'paid'");
    if sqlx::query(&q).bind(now_ms()).bind(gateway_payment_id).bind(id).execute(&mut *tx.tx).await?.rows_affected() == 0 {
        return Ok(false);
    }
    tx.touch("payment_requests");
    let ids = r.bills();
    let q = tx.sql(&open_bills(ids.len().max(1)));
    let mut q = sqlx::query_as::<_, Open>(&q);
    for b in &ids {
        q = q.bind(b);
    }
    let open: Vec<Open> = q.fetch_all(&mut *tx.tx).await?;
    let due: i64 = open.iter().map(|o| o.balance).sum();
    // The fee is a small bill of its own, made only when it was really paid on top of what was due.
    let fee = if due > 0 && r.fee > 0 && amount >= due.min(r.amount - r.fee) + r.fee { r.fee } else { 0 };
    let take = amount.min(due + fee);
    let excess = amount - take;
    let mut receipt = None;
    if let Some(first) = open.first() {
        let p = PaymentIn {
            method: if r.kind == "upi_qr" { Method::Upi } else { Method::Online },
            amount: Some(take),
            tendered: None,
            reference: Some(gateway_payment_id.to_owned()),
        };
        let mut bills: Vec<String> = open.iter().map(|o| o.id.clone()).collect();
        let mut own = None;
        if fee > 0 {
            own = Some(fee_bill(&mut tx, &first.clinic_id, first.patient_id.as_deref(), fee).await?);
            bills.extend(own.clone());
        }
        let paid =
            billing::pay_first(&mut tx, own.as_deref(), &first.clinic_id, first.patient_id.as_deref(), &bills, false, &p, "", &first.source_module).await?;
        if let Some(patient) = &first.patient_id {
            billing::queue_receipt(&mut tx, patient, &paid.receipt_no, take).await?;
        }
        receipt = Some(paid.receipt_no);
    }
    let q = tx.sql("UPDATE payment_requests SET receipt_no = ?, excess = ? WHERE id = ?");
    sqlx::query(&q).bind(&receipt).bind(excess).bind(id).execute(&mut *tx.tx).await?;
    let late = super::booking_steps::paid(&mut tx, id).await?;
    let clinic: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM invoices WHERE id = ?")).bind(&r.first_invoice_id).fetch_optional(&mut *tx.tx).await?;
    if let Some(clinic) = clinic {
        let title = match (&late, excess) {
            (Some(_), _) => "Paid too late: give money back",
            (None, 0) => "Paid online",
            _ => "Paid online twice: give money back",
        };
        let body = match (&receipt, excess) {
            _ if late.is_some() => format!("{} Refund {} in Razorpay: {gateway_payment_id}", late.unwrap_or_default(), Paise(amount)),
            (Some(n), 0) => format!("{}, receipt {n}", Paise(take)),
            (_, x) => format!("{} came for a bill already settled. Refund it in Razorpay: {gateway_payment_id}", Paise(x)),
        };
        notify_clinic(&mut tx, &[Role::BillingStaff, Role::Accountant], &clinic, None, "payment.online", title, &body, "/bills").await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Send the link to the patient by the ways the clinic uses.
pub async fn send(db: &Db, r: &Request) -> Result<()> {
    let Some(url) = &r.url else { return Err(StoreError::Invalid("Only a link can be sent".into())) };
    let who: Option<(Option<String>, String, Option<String>)> =
        sqlx::query_as(&db.sql("SELECT i.patient_id, i.clinic_id, p.phone_e164 FROM invoices i LEFT JOIN patients p ON p.id = i.patient_id WHERE i.id = ?"))
            .bind(&r.first_invoice_id)
            .fetch_optional(db.pool())
            .await?;
    let Some((Some(patient), clinic, Some(_))) = who else {
        return Err(StoreError::Invalid("This patient has no phone number".into()));
    };
    let mut tx: Tx = db.begin().await?;
    if !super::patient_messages::is_on(&mut tx, "payment.link").await? {
        return Err(StoreError::Invalid("Payment links are switched off in Settings, Patient messages".into()));
    }
    let t = super::patient_messages::Tell {
        event: "payment.link",
        patient_id: &patient,
        clinic_id: Some(&clinic),
        detail: format!("{} at {url}", Paise(r.amount)),
        key: r.id.clone(),
    };
    super::patient_messages::tell(&mut tx, t).await?;
    tx.commit().await
}
