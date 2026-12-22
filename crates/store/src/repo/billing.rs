//! Billing counter (reception) and the shared bill/payment code used by the pharmacy counter.

use super::notifications::{self, New};
use crate::{Db, Result, StoreError, Tx, now_ms, outbox, today};
use clinicflow_domain::billing::{self, Due, Line, Method};
use clinicflow_domain::visit::{ReadyReason, VisitStatus};
use clinicflow_domain::{Paise, numbering};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub category: String,
    pub price: i64,
    pub gst_pct: i64,
    pub doctor_share: i64,
}

pub async fn services(db: &Db) -> Result<Vec<Service>> {
    Ok(sqlx::query_as("SELECT id, name, category, price, gst_pct, doctor_share FROM services WHERE active = 1 AND deleted_at IS NULL ORDER BY category, name")
        .fetch_all(db.pool())
        .await?)
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct CreditAccount {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub credit_days: i64,
    pub credit_limit: i64,
}

pub async fn credit_accounts(db: &Db) -> Result<Vec<CreditAccount>> {
    Ok(sqlx::query_as("SELECT id, name, kind, credit_days, credit_limit FROM credit_accounts WHERE deleted_at IS NULL ORDER BY name")
        .fetch_all(db.pool())
        .await?)
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Charge {
    pub id: String,
    pub visit_id: String,
    pub service_id: String,
    pub name: String,
    pub category: String,
    pub price: i64,
    pub gst_pct: i64,
    pub qty: i64,
    pub doctor_id: Option<String>,
    pub doctor_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadyCard {
    pub visit_id: String,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: String,
    pub doctor_id: String,
    pub doctor_name: String,
    pub status: String,
    pub since: i64,
    pub reasons: Vec<ReadyReason>,
    pub items: Vec<Charge>,
    pub earlier_due: i64,
}

#[derive(sqlx::FromRow)]
struct ReadyVisit {
    id: String,
    patient_id: String,
    patient_name: String,
    age: Option<i64>,
    mrn: String,
    token: String,
    doctor_id: String,
    doctor_name: String,
    status: String,
    since: i64,
}

/// Today's patients with something to pay: unbilled charges, or a booked visit to pay before check-in.
pub async fn ready_to_bill(db: &Db) -> Result<Vec<ReadyCard>> {
    let visits: Vec<ReadyVisit> = sqlx::query_as(&db.sql(
        "SELECT v.id, p.id AS patient_id, p.name AS patient_name, p.age, p.mrn, v.token, d.id AS doctor_id, d.name AS doctor_name, v.status, COALESCE(v.finished_at, v.checked_in_at) AS since \
         FROM visits v JOIN patients p ON p.id = v.patient_id JOIN doctors d ON d.id = v.doctor_id \
         WHERE v.visit_date = ? AND v.status NOT IN ('cancelled', 'no_show') AND v.deleted_at IS NULL \
         AND EXISTS (SELECT 1 FROM visit_charges c WHERE c.visit_id = v.id AND c.billed_bill_id IS NULL AND c.deleted_at IS NULL) ORDER BY since",
    ))
    .bind(today())
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::with_capacity(visits.len());
    for v in visits {
        let items = unbilled_charges(db, &v.id).await?;
        let earlier_due = patient_due(db, &v.patient_id).await?;
        let mut reasons = Vec::new();
        match VisitStatus::parse(&v.status) {
            Some(VisitStatus::Finished) => reasons.push(ReadyReason::DoctorFinished),
            Some(VisitStatus::AwaitingPayment) => reasons.push(ReadyReason::PayBeforeCheckIn),
            _ if items.iter().any(|i| i.category == "Lab" || i.category == "Scans") => reasons.push(ReadyReason::PayBeforeTests),
            _ => {}
        }
        if earlier_due > 0 {
            reasons.push(ReadyReason::EarlierDue);
        }
        out.push(ReadyCard {
            visit_id: v.id,
            patient_id: v.patient_id,
            patient_name: v.patient_name,
            age: v.age,
            mrn: v.mrn,
            token: v.token,
            doctor_id: v.doctor_id,
            doctor_name: v.doctor_name,
            status: v.status,
            since: v.since,
            reasons,
            items,
            earlier_due,
        });
    }
    Ok(out)
}

pub async fn unbilled_charges(db: &Db, visit_id: &str) -> Result<Vec<Charge>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT c.id, c.visit_id, s.id AS service_id, s.name, s.category, s.price, s.gst_pct, c.qty, c.doctor_id, d.name AS doctor_name \
         FROM visit_charges c JOIN services s ON s.id = c.service_id LEFT JOIN doctors d ON d.id = c.doctor_id \
         WHERE c.visit_id = ? AND c.billed_bill_id IS NULL AND c.deleted_at IS NULL ORDER BY c.id",
    ))
    .bind(visit_id)
    .fetch_all(db.pool())
    .await?)
}

/// What the patient still owes on earlier bills (not charged to an insurance or company account).
pub async fn patient_due(db: &Db, patient_id: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql("SELECT CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM bills WHERE patient_id = ? AND balance > 0 AND credit_account_id IS NULL AND status IN ('issued', 'partially_paid')"))
        .bind(patient_id)
        .fetch_one(db.pool())
        .await?)
}

/// One line going onto a bill, with where it came from.
#[derive(Debug, Clone)]
pub struct LineIn {
    pub line: Line,
    pub service_id: Option<String>,
    pub medicine_id: Option<String>,
    pub batch_id: Option<String>,
    pub doctor_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BillOut {
    pub bill_id: String,
    pub bill_no: String,
    pub total: i64,
    pub gst: i64,
    pub discount: i64,
    pub round_off: i64,
    pub paid: i64,
    pub balance: i64,
    pub receipt_no: Option<String>,
    pub change: Option<i64>,
    pub billed_to: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn insert_bill(
    tx: &mut Tx,
    source: &str,
    patient_id: Option<&str>,
    visit_id: Option<&str>,
    credit_account_id: Option<&str>,
    discount_pct: i64,
    lines: &[LineIn],
    user_id: &str,
) -> Result<(String, String, billing::Totals)> {
    let plain: Vec<Line> = lines.iter().map(|l| l.line.clone()).collect();
    let t = billing::totals(&plain, discount_pct).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let day = today();
    let yymm = format!("{}{}", &day[2..4], &day[5..7]);
    let prefix = if source == "pharmacy" { "PH" } else { "INV" };
    let n = tx.next_number(&format!("bill:{prefix}:{yymm}")).await?;
    let bill_no = numbering::bill_no(prefix, &yymm, n);
    let id = clinicflow_domain::new_id();
    let q = tx.sql("INSERT INTO bills (id, bill_no, source, patient_id, visit_id, credit_account_id, visit_date, subtotal, discount, discount_pct, gst, round_off, total, paid, balance, status, created_by, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, 'issued', ?, ?, 1, ?, ?)");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(&bill_no)
        .bind(source)
        .bind(patient_id)
        .bind(visit_id)
        .bind(credit_account_id)
        .bind(&day)
        .bind(t.subtotal.0)
        .bind(t.discount.0)
        .bind(discount_pct)
        .bind(t.gst.0)
        .bind(t.round_off.0)
        .bind(t.total.0)
        .bind(t.total.0)
        .bind(user_id)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("bills", &id, "insert", &json!({"bill_no": bill_no, "source": source, "total": t.total.0, "patient_id": patient_id})).await?;
    for (l, lt) in lines.iter().zip(&t.lines) {
        let lid = clinicflow_domain::new_id();
        let q = tx.sql("INSERT INTO bill_lines (id, bill_id, name, service_id, medicine_id, batch_id, doctor_id, unit_price, qty, gst_pct, discount, gst, total, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)");
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q)
            .bind(&lid)
            .bind(&id)
            .bind(&l.line.name)
            .bind(&l.service_id)
            .bind(&l.medicine_id)
            .bind(&l.batch_id)
            .bind(&l.doctor_id)
            .bind(l.line.unit_price.0)
            .bind(l.line.qty)
            .bind(l.line.gst_pct)
            .bind(lt.discount.0)
            .bind(lt.gst.0)
            .bind(lt.total.0)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("bill_lines", &lid, "insert", &json!({"bill_id": id, "name": l.line.name, "qty": l.line.qty, "total": lt.total.0})).await?;
    }
    Ok((id, bill_no, t))
}

#[derive(Debug, Clone, Deserialize)]
pub struct PaymentIn {
    pub method: Method,
    /// Amount to collect; defaults to everything due.
    pub amount: Option<i64>,
    /// Cash given by the patient (to work out change).
    pub tendered: Option<i64>,
    /// UPI UTR or card slip number.
    pub reference: Option<String>,
}

pub(crate) struct Paid {
    pub receipt_no: String,
    pub amount: i64,
    pub change: Option<i64>,
}

/// Take one payment for `bill_ids` (and, when asked, the patient's earlier dues), oldest first.
pub(crate) async fn pay(
    tx: &mut Tx,
    patient_id: Option<&str>,
    bill_ids: &[String],
    collect_dues: bool,
    p: &PaymentIn,
    user_id: &str,
    counter: &str,
) -> Result<Paid> {
    if p.method == Method::Credit {
        return Err(StoreError::Invalid("Use Bill to account for credit".into()));
    }
    if p.method.needs_reference() && p.reference.as_deref().is_none_or(|r| r.trim().is_empty()) {
        return Err(StoreError::Invalid(format!("Enter the {} reference", if p.method == Method::Upi { "UPI" } else { "card slip" })));
    }
    let mut dues: Vec<Due> = Vec::new();
    for id in bill_ids {
        let r: (String, i64) = sqlx::query_as(&tx.sql("SELECT visit_date, balance FROM bills WHERE id = ?")).bind(id).fetch_one(&mut *tx.tx).await?;
        dues.push(Due { bill_id: id.clone(), visit_date: r.0, balance: Paise(r.1) });
    }
    if collect_dues && let Some(pid) = patient_id {
        let older: Vec<(String, String, i64)> = sqlx::query_as(&tx.sql("SELECT id, visit_date, balance FROM bills WHERE patient_id = ? AND balance > 0 AND credit_account_id IS NULL AND status IN ('issued', 'partially_paid')"))
            .bind(pid)
            .fetch_all(&mut *tx.tx)
            .await?;
        for (id, d, b) in older {
            if !bill_ids.contains(&id) {
                dues.push(Due { bill_id: id, visit_date: d, balance: Paise(b) });
            }
        }
    }
    let due: Paise = dues.iter().map(|d| d.balance).sum();
    let amount = Paise(p.amount.unwrap_or(due.0));
    if amount <= Paise::ZERO {
        return Err(StoreError::Invalid("Nothing to collect".into()));
    }
    let allocations = billing::allocate(amount, &dues).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let change = match (p.method, p.tendered) {
        (Method::Cash, Some(t)) => Some(billing::change(Paise(t), amount).ok_or_else(|| StoreError::Invalid("Cash given is less than the amount".into()))?.0),
        _ => None,
    };
    let day = today();
    let yymm = format!("{}{}", &day[2..4], &day[5..7]);
    let receipt_no = numbering::bill_no("RC", &yymm, tx.next_number(&format!("receipt:{yymm}")).await?);
    let pay_id = clinicflow_domain::new_id();
    let q = tx.sql("INSERT INTO payments (id, receipt_no, patient_id, method, amount, tendered, reference, counter, collected_by, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&pay_id)
        .bind(&receipt_no)
        .bind(patient_id)
        .bind(p.method.as_str())
        .bind(amount.0)
        .bind(p.tendered)
        .bind(&p.reference)
        .bind(counter)
        .bind(user_id)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("payments", &pay_id, "insert", &json!({"receipt_no": receipt_no, "method": p.method.as_str(), "amount": amount.0})).await?;
    for a in &allocations {
        let aid = clinicflow_domain::new_id();
        let q =
            tx.sql("INSERT INTO payment_allocations (id, payment_id, bill_id, amount, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 1, ?, ?)");
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(&aid).bind(&pay_id).bind(&a.bill_id).bind(a.amount.0).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
        let q = tx.sql("UPDATE bills SET paid = paid + ?, balance = balance - ?, status = CASE WHEN balance - ? <= 0 THEN 'paid' ELSE 'partially_paid' END, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(a.amount.0).bind(a.amount.0).bind(a.amount.0).bind(hlc).bind(dev).bind(&a.bill_id).execute(&mut *tx.tx).await?;
        tx.log("bills", &a.bill_id, "update", &json!({"paid_more": a.amount.0})).await?;
    }
    Ok(Paid { receipt_no, amount: amount.0, change })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtraLine {
    pub service_id: String,
    #[serde(default = "one")]
    pub qty: i64,
    pub doctor_id: Option<String>,
}

fn one() -> i64 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct CounterBill {
    pub patient_id: String,
    pub visit_id: Option<String>,
    /// Unbilled visit charges to put on this bill (by charge id). Quantities may be changed at the counter.
    #[serde(default)]
    pub charges: Vec<ChargeQty>,
    /// Services added at the counter.
    #[serde(default)]
    pub extra: Vec<ExtraLine>,
    #[serde(default)]
    pub discount_pct: i64,
    /// Bill to an insurance or company account instead of the patient.
    pub credit_account_id: Option<String>,
    /// Collect now. `None` leaves the bill due.
    pub payment: Option<PaymentIn>,
    #[serde(default)]
    pub collect_dues: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChargeQty {
    pub id: String,
    pub qty: i64,
}

/// Reception's "Pay" / "Bill to account".
pub async fn counter_bill(tx: &mut Tx, b: &CounterBill, user_id: &str, is_admin: bool, max_discount_pct: i64) -> Result<BillOut> {
    billing::check_discount(b.discount_pct, max_discount_pct, is_admin).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let mut lines = Vec::new();
    for c in &b.charges {
        let row: Option<(String, String, i64, i64, Option<String>, String)> = sqlx::query_as(&tx.sql(
            "SELECT s.id, s.name, s.price, s.gst_pct, c.doctor_id, c.visit_id FROM visit_charges c JOIN services s ON s.id = c.service_id WHERE c.id = ? AND c.billed_bill_id IS NULL",
        ))
        .bind(&c.id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (sid, name, price, gst, doc, visit) = row.ok_or_else(|| StoreError::Conflict("A line was already billed. Reload the list.".into()))?;
        if b.visit_id.as_deref() != Some(visit.as_str()) {
            return Err(StoreError::Invalid("Charge is from another visit".into()));
        }
        lines.push(LineIn {
            line: Line { name, unit_price: Paise(price), qty: c.qty, gst_pct: gst, price_includes_gst: false },
            service_id: Some(sid),
            medicine_id: None,
            batch_id: None,
            doctor_id: doc,
        });
    }
    for e in &b.extra {
        let row: Option<(String, i64, i64)> = sqlx::query_as(&tx.sql("SELECT name, price, gst_pct FROM services WHERE id = ? AND active = 1"))
            .bind(&e.service_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
        let (name, price, gst) = row.ok_or_else(|| StoreError::Invalid("Unknown service".into()))?;
        lines.push(LineIn {
            line: Line { name, unit_price: Paise(price), qty: e.qty, gst_pct: gst, price_includes_gst: false },
            service_id: Some(e.service_id.clone()),
            medicine_id: None,
            batch_id: None,
            doctor_id: e.doctor_id.clone(),
        });
    }
    let account = match &b.credit_account_id {
        Some(id) => Some(
            sqlx::query_as::<_, (String, i64)>(&tx.sql("SELECT name, credit_limit FROM credit_accounts WHERE id = ?"))
                .bind(id)
                .fetch_optional(&mut *tx.tx)
                .await?
                .ok_or_else(|| StoreError::Invalid("Unknown account".into()))?,
        ),
        None => None,
    };
    let (bill_id, bill_no, t) =
        insert_bill(tx, "reception", Some(&b.patient_id), b.visit_id.as_deref(), b.credit_account_id.as_deref(), b.discount_pct, &lines, user_id).await?;
    if let (Some((name, limit)), Some(id)) = (&account, &b.credit_account_id) {
        let open: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM bills WHERE credit_account_id = ? AND balance > 0"))
            .bind(id)
            .fetch_one(&mut *tx.tx)
            .await?;
        if *limit > 0 && open > *limit && !is_admin {
            return Err(StoreError::Conflict(format!("{name} is over its credit limit ({}).", Paise(*limit))));
        }
    }
    for c in &b.charges {
        let q = tx.sql("UPDATE visit_charges SET billed_bill_id = ?, qty = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(&bill_id).bind(c.qty).bind(hlc).bind(dev).bind(&c.id).execute(&mut *tx.tx).await?;
        tx.log("visit_charges", &c.id, "update", &json!({"billed_bill_id": bill_id})).await?;
    }
    let mut out = BillOut {
        bill_id: bill_id.clone(),
        bill_no,
        total: t.total.0,
        gst: t.gst.0,
        discount: t.discount.0,
        round_off: t.round_off.0,
        paid: 0,
        balance: t.total.0,
        receipt_no: None,
        change: None,
        billed_to: account.map(|a| a.0),
    };
    if let (Some(p), None) = (&b.payment, &b.credit_account_id) {
        let paid = pay(tx, Some(&b.patient_id), std::slice::from_ref(&bill_id), b.collect_dues, p, user_id, "reception").await?;
        let bal: i64 = sqlx::query_scalar(&tx.sql("SELECT balance FROM bills WHERE id = ?")).bind(&bill_id).fetch_one(&mut *tx.tx).await?;
        out.paid = paid.amount;
        out.balance = bal;
        out.receipt_no = Some(paid.receipt_no.clone());
        out.change = paid.change;
        queue_receipt(tx, &b.patient_id, &paid.receipt_no, paid.amount).await?;
    }
    // A booked visit that had to pay first is checked in once its bill is settled (or sent to an account).
    if let Some(v) = &b.visit_id {
        let status: Option<String> = sqlx::query_scalar(&tx.sql("SELECT status FROM visits WHERE id = ?")).bind(v).fetch_optional(&mut *tx.tx).await?;
        if status.as_deref() == Some(VisitStatus::AwaitingPayment.as_str()) && (out.balance == 0 || out.billed_to.is_some()) {
            super::visits::set_status(tx, v, VisitStatus::Waiting).await?;
            notifications::notify(
                tx,
                New {
                    user_id: None,
                    role: Some("doctor"),
                    kind: "queue.checked_in",
                    title: "Patient checked in".into(),
                    body: format!("Paid and waiting. Bill {}", out.bill_no),
                    link: Some("/queue".into()),
                    urgent: false,
                },
            )
            .await?;
        }
    }
    Ok(out)
}

/// WhatsApp receipt (sent by the outbox worker when the tenant has a connected number).
pub(crate) async fn queue_receipt(tx: &mut Tx, patient_id: &str, receipt_no: &str, amount: i64) -> Result<()> {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as(&tx.sql("SELECT name, phone FROM patients WHERE id = ?")).bind(patient_id).fetch_optional(&mut *tx.tx).await?;
    if let Some((name, Some(phone))) = row {
        outbox::enqueue(
            tx,
            "whatsapp.template",
            &format!("receipt:{receipt_no}"),
            &json!({"to": phone, "event": "payment.received", "vars": [name, format!("{} (receipt {receipt_no})", Paise(amount)), "the clinic"]}),
        )
        .await?;
    }
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct BillSummary {
    pub id: String,
    pub bill_no: String,
    pub source: String,
    pub patient_name: Option<String>,
    pub total: i64,
    pub paid: i64,
    pub balance: i64,
    pub status: String,
    pub created_at: i64,
}

pub async fn billed_today(db: &Db, source: &str) -> Result<Vec<BillSummary>> {
    Ok(sqlx::query_as(&db.sql("SELECT b.id, b.bill_no, b.source, p.name AS patient_name, b.total, b.paid, b.balance, b.status, b.created_at FROM bills b LEFT JOIN patients p ON p.id = b.patient_id WHERE b.visit_date = ? AND b.source = ? ORDER BY b.created_at DESC"))
        .bind(today())
        .bind(source)
        .fetch_all(db.pool())
        .await?)
}
