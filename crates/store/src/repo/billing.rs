//! Billing counter (reception) and the invoice/payment code shared with the pharmacy counter (today's `services`,
//! `service_prices`, `credit_accounts`, `invoices`, `invoice_items`, `payments`, `payment_allocations`).
//! Invoice: draft → issued → partially_paid → paid. Payments are spread over open invoices, oldest first.

use super::encounters;
use super::lab::{V, insert, update};
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::billing::{self, Due, Line, Method};
use clinicflow_domain::encounter::{EncounterStatus, ReadyReason};
use clinicflow_domain::roles::Role;
use clinicflow_domain::{Paise, numbering};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Service {
    pub id: String,
    pub code: String,
    pub name: String,
    pub category: String,
    pub module: String,
    pub default_price: i64,
    pub tax_rate: i64,
    pub is_practitioner_fee: i64,
}

/// What can be billed, at this clinic's prices.
pub async fn services(db: &Db, clinic_id: Option<&str>) -> Result<Vec<Service>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT s.id, s.code, s.name, s.category, s.module, COALESCE(sp.price, s.default_price) AS default_price, COALESCE(sp.tax_rate, s.tax_rate) AS tax_rate, s.is_practitioner_fee \
         FROM services s LEFT JOIN service_prices sp ON sp.service_id = s.id AND sp.clinic_id = ? AND sp.is_active = 1 AND sp.deleted_at IS NULL \
         WHERE s.is_active = 1 AND s.deleted_at IS NULL ORDER BY s.category, s.name",
    ))
    .bind(clinic_id.unwrap_or_default())
    .fetch_all(db.pool())
    .await?)
}

/// Nothing to pay for a visit on the list: its draft goes away, with the reason kept.
pub async fn put_aside(tx: &mut Tx, invoice_id: &str, reason: &str) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why there is nothing to bill".into()));
    }
    let q = tx.sql("SELECT status FROM invoices WHERE id = ? AND source_module = 'reception' AND deleted_at IS NULL");
    let status: Option<String> = sqlx::query_scalar(&q).bind(invoice_id).fetch_optional(&mut *tx.tx).await?;
    if status.ok_or(StoreError::NotFound)? != "draft" {
        return Err(StoreError::Conflict("This bill was already issued. Reload the list.".into()));
    }
    let now = Some(now_ms());
    update(tx, "invoices", invoice_id, &[("void_reason", V::T(Some(reason))), ("voided_at", V::N(now)), ("deleted_at", V::N(now))]).await
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct CreditAccount {
    pub id: String,
    pub code: String,
    pub name: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub credit_days: i64,
    pub credit_limit: i64,
    pub is_active: i64,
}

/// `all`: also those not in use.
pub async fn credit_accounts(db: &Db, all: bool) -> Result<Vec<CreditAccount>> {
    let used = if all { "" } else { "is_active = 1 AND " };
    Ok(sqlx::query_as(&format!(
        "SELECT id, code, name, type, credit_days, credit_limit, is_active FROM credit_accounts WHERE {used}deleted_at IS NULL ORDER BY name"
    ))
    .fetch_all(db.pool())
    .await?)
}

/// An insurance company or a business that pays for its people.
#[derive(Debug, Clone, Default, Serialize, Deserialize, sqlx::FromRow)]
#[serde(default)]
pub struct AccountInput {
    pub name: String,
    /// insurance | corporate
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub contact_name: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub gstin: Option<String>,
    pub address: Option<String>,
    /// Paise; 0: no limit.
    pub credit_limit: i64,
    pub credit_days: i64,
    pub is_active: i64,
}

pub async fn account_details(db: &Db, id: &str) -> Result<AccountInput> {
    let q = db.sql(
        "SELECT name, type, contact_name, phone, email, gstin, address, credit_limit, credit_days, is_active FROM credit_accounts WHERE id = ? AND deleted_at IS NULL",
    );
    sqlx::query_as(&q).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

/// Add an account, or change one (`id`).
pub async fn save_account(tx: &mut Tx, id: Option<&str>, a: &AccountInput) -> Result<String> {
    let name = a.name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(StoreError::Invalid("Give the insurance or company a name".into()));
    }
    if !["insurance", "corporate"].contains(&a.kind.as_str()) {
        return Err(StoreError::Invalid("Choose insurance or company".into()));
    }
    if !(0..=365).contains(&a.credit_days) || a.credit_limit < 0 {
        return Err(StoreError::Invalid("Days to pay: 0 to 365. The limit cannot be below zero.".into()));
    }
    let text = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let gstin = text(&a.gstin).map(|g| g.to_uppercase());
    if gstin.as_ref().is_some_and(|g| g.len() != 15) {
        return Err(StoreError::Invalid("A GSTIN has 15 characters".into()));
    }
    let q = tx.sql("SELECT id FROM credit_accounts WHERE LOWER(name) = ? AND deleted_at IS NULL");
    let same: Option<String> = sqlx::query_scalar(&q).bind(name.to_lowercase()).fetch_optional(&mut *tx.tx).await?;
    if same.is_some_and(|s| Some(s.as_str()) != id) {
        return Err(StoreError::Conflict(format!("{name} is already in the list")));
    }
    let (contact, phone, email, address) = (text(&a.contact_name), text(&a.phone), text(&a.email), text(&a.address));
    let mut cols = vec![
        ("name", V::T(Some(name))),
        ("type", V::T(Some(&a.kind))),
        ("contact_name", V::T(contact.as_deref())),
        ("phone", V::T(phone.as_deref())),
        ("email", V::T(email.as_deref())),
        ("gstin", V::T(gstin.as_deref())),
        ("address", V::T(address.as_deref())),
        ("credit_limit", V::N(Some(a.credit_limit))),
        ("credit_days", V::N(Some(a.credit_days))),
        ("is_active", V::N(Some(i64::from(a.is_active != 0)))),
    ];
    if let Some(id) = id {
        let q = tx.sql("SELECT id FROM credit_accounts WHERE id = ? AND deleted_at IS NULL");
        let known: Option<String> = sqlx::query_scalar(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
        update(tx, "credit_accounts", &known.ok_or(StoreError::NotFound)?, &cols).await?;
        return Ok(id.to_owned());
    }
    let id = clinicflow_domain::new_id();
    let code = name.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>().to_uppercase() + &id[id.len() - 4..].to_uppercase();
    cols.push(("code", V::T(Some(&code))));
    insert(tx, "credit_accounts", &id, &cols).await?;
    Ok(id)
}

/// A line waiting on an encounter's draft invoice.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Charge {
    pub id: String,
    pub invoice_id: String,
    pub service_id: Option<String>,
    pub description: String,
    pub category: Option<String>,
    pub unit_price: i64,
    pub tax_rate: i64,
    pub quantity: i64,
    pub practitioner_id: Option<String>,
    pub practitioner_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadyCard {
    pub encounter_id: String,
    pub invoice_id: String,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: Option<String>,
    pub practitioner_id: Option<String>,
    pub practitioner_name: Option<String>,
    pub status: String,
    /// `YYYY-MM-DD`: a visit of an earlier day stays until it is billed or put aside.
    pub visit_date: String,
    pub since: i64,
    pub reasons: Vec<ReadyReason>,
    pub items: Vec<Charge>,
    pub earlier_due: i64,
}

/// Patients with something to pay: a draft invoice with lines (doctor finished, tests to pay first, or a booked visit
/// to pay before check-in). A visit nobody billed stays on the list on later days; someone who never came in does not.
pub async fn ready_to_bill(db: &Db, clinic_id: Option<&str>) -> Result<Vec<ReadyCard>> {
    let drafts: Vec<(String, String)> = sqlx::query_as(&db.sql(
        "SELECT i.id, i.encounter_id FROM invoices i JOIN encounters e ON e.id = i.encounter_id \
         WHERE i.status = 'draft' AND i.source_module = 'reception' AND (i.visit_date = ? OR e.status <> 'planned') AND (? IS NULL OR i.clinic_id = ?) AND i.deleted_at IS NULL AND e.status <> 'cancelled' \
         AND EXISTS (SELECT 1 FROM invoice_items it WHERE it.invoice_id = i.id AND it.deleted_at IS NULL) ORDER BY i.created_at",
    ))
    .bind(today())
    .bind(clinic_id)
    .bind(clinic_id)
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::with_capacity(drafts.len());
    for (invoice_id, encounter_id) in drafts {
        let e = encounters::get(db, &encounter_id).await?;
        let items = draft_items(db, &invoice_id).await?;
        let earlier_due = patient_due(db, &e.patient_id).await?;
        let mut reasons = Vec::new();
        match EncounterStatus::parse(&e.status) {
            Some(EncounterStatus::Finished) => reasons.push(ReadyReason::DoctorFinished),
            Some(EncounterStatus::Planned) => reasons.push(ReadyReason::PayBeforeCheckIn),
            _ if items.iter().any(|i| matches!(i.category.as_deref(), Some("Lab" | "Scans"))) => reasons.push(ReadyReason::PayBeforeTests),
            _ => {}
        }
        if earlier_due > 0 {
            reasons.push(ReadyReason::EarlierDue);
        }
        out.push(ReadyCard {
            encounter_id: e.id,
            invoice_id,
            patient_id: e.patient_id,
            patient_name: e.patient_name,
            age: e.age,
            mrn: e.mrn,
            token: e.token,
            practitioner_id: e.practitioner_id,
            practitioner_name: e.practitioner_name,
            status: e.status,
            visit_date: e.visit_date,
            since: e.created_at,
            reasons,
            items,
            earlier_due,
        });
    }
    out.sort_by_key(|c| c.since);
    Ok(out)
}

pub async fn draft_items(db: &Db, invoice_id: &str) -> Result<Vec<Charge>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT it.id, it.invoice_id, it.service_id, it.description, s.category, it.unit_price, it.tax_rate, it.quantity, it.practitioner_id, d.name AS practitioner_name \
         FROM invoice_items it LEFT JOIN services s ON s.id = it.service_id LEFT JOIN practitioners d ON d.id = it.practitioner_id \
         WHERE it.invoice_id = ? AND it.deleted_at IS NULL ORDER BY it.sort, it.id",
    ))
    .bind(invoice_id)
    .fetch_all(db.pool())
    .await?)
}

/// What the patient still owes on earlier invoices (not charged to an insurance or company account).
pub async fn patient_due(db: &Db, patient_id: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM invoices WHERE patient_id = ? AND balance > 0 AND credit_account_id IS NULL AND status IN ('issued', 'partially_paid') AND deleted_at IS NULL",
    ))
    .bind(patient_id)
    .fetch_one(db.pool())
    .await?)
}

/// One line going onto an invoice, with where it came from.
#[derive(Debug, Clone)]
pub struct LineIn {
    pub line: Line,
    pub service_id: Option<String>,
    pub medicine_id: Option<String>,
    pub batch_id: Option<String>,
    pub practitioner_id: Option<String>,
    pub health_package_id: Option<String>,
}

/// What the counter shows after Pay / Bill to account.
#[derive(Debug, Clone, Serialize)]
pub struct InvoiceOut {
    pub invoice_id: String,
    pub invoice_no: String,
    pub total: i64,
    pub tax_total: i64,
    pub discount_total: i64,
    pub rounding: i64,
    pub amount_paid: i64,
    pub balance: i64,
    pub receipt_no: Option<String>,
    pub change: Option<i64>,
    pub billed_to: Option<String>,
}

/// The header of an invoice being issued.
/// service_id, description, unit_price, tax_rate, practitioner_id, invoice_id of a draft line.
type DraftLine = (Option<String>, String, i64, i64, Option<String>, String);

pub(crate) struct Header<'a> {
    pub source_module: &'a str,
    pub clinic_id: &'a str,
    pub patient_id: Option<&'a str>,
    pub encounter_id: Option<&'a str>,
    pub credit_account_id: Option<&'a str>,
    pub discount_pct: i64,
    pub user_id: &'a str,
}

/// Issue an invoice with these lines: a new one, or (`draft`) the encounter's draft, whose old lines are replaced.
pub(crate) async fn issue_invoice(tx: &mut Tx, draft: Option<&str>, h: &Header<'_>, lines: &[LineIn]) -> Result<(String, String, billing::Totals)> {
    let plain: Vec<Line> = lines.iter().map(|l| l.line.clone()).collect();
    let t = billing::totals(&plain, h.discount_pct).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let invoice_no = tx.issue_number(numbering::INVOICE, h.clinic_id).await?;
    let now = now_ms();
    let id = match draft {
        Some(d) => {
            let q = tx.sql(
                "UPDATE invoices SET invoice_no = ?, credit_account_id = ?, status = 'issued', subtotal = ?, discount_total = ?, discount_percent = ?, tax_total = ?, rounding = ?, total = ?, balance = ?, issued_at = ?, \
                 version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND status = 'draft'",
            );
            let (hlc, dev) = (tx.hlc(), tx.device());
            let r = sqlx::query(&q)
                .bind(&invoice_no)
                .bind(h.credit_account_id)
                .bind(t.subtotal.0)
                .bind(t.discount.0)
                .bind(h.discount_pct)
                .bind(t.gst.0)
                .bind(t.round_off.0)
                .bind(t.total.0)
                .bind(t.total.0)
                .bind(now)
                .bind(hlc)
                .bind(dev)
                .bind(d)
                .execute(&mut *tx.tx)
                .await?;
            if r.rows_affected() != 1 {
                return Err(StoreError::Conflict("This bill was already issued. Reload the list.".into()));
            }
            let q = tx.sql("UPDATE invoice_items SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE invoice_id = ? AND deleted_at IS NULL");
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q).bind(now).bind(hlc).bind(dev).bind(d).execute(&mut *tx.tx).await?;
            tx.log("invoice_items", d, "delete_draft_lines", &json!({"invoice_id": d})).await?;
            d.to_owned()
        }
        None => {
            let id = clinicflow_domain::new_id();
            let q = tx.sql(
                "INSERT INTO invoices (id, invoice_no, clinic_id, patient_id, credit_account_id, source_module, encounter_id, visit_date, status, currency, subtotal, discount_total, discount_percent, tax_total, rounding, total, amount_paid, amount_refunded, balance, issued_at, created_by, created_at, version, updated_at, updated_by_device) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'issued', 'INR', ?, ?, ?, ?, ?, ?, 0, 0, ?, ?, ?, ?, 1, ?, ?)",
            );
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q)
                .bind(&id)
                .bind(&invoice_no)
                .bind(h.clinic_id)
                .bind(h.patient_id)
                .bind(h.credit_account_id)
                .bind(h.source_module)
                .bind(h.encounter_id)
                .bind(today())
                .bind(t.subtotal.0)
                .bind(t.discount.0)
                .bind(h.discount_pct)
                .bind(t.gst.0)
                .bind(t.round_off.0)
                .bind(t.total.0)
                .bind(t.total.0)
                .bind(now)
                .bind(h.user_id)
                .bind(now)
                .bind(hlc)
                .bind(dev)
                .execute(&mut *tx.tx)
                .await?;
            id
        }
    };
    tx.log("invoices", &id, "issue", &json!({"invoice_no": invoice_no, "source_module": h.source_module, "total": t.total.0, "patient_id": h.patient_id}))
        .await?;
    for (i, (l, lt)) in lines.iter().zip(&t.lines).enumerate() {
        let lid = clinicflow_domain::new_id();
        let q = tx.sql(
            "INSERT INTO invoice_items (id, invoice_id, service_id, medicine_id, batch_id, practitioner_id, health_package_id, description, quantity, unit_price, price_includes_tax, discount, tax_rate, tax_amount, total, sort, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q)
            .bind(&lid)
            .bind(&id)
            .bind(&l.service_id)
            .bind(&l.medicine_id)
            .bind(&l.batch_id)
            .bind(&l.practitioner_id)
            .bind(&l.health_package_id)
            .bind(&l.line.name)
            .bind(l.line.qty)
            .bind(l.line.unit_price.0)
            .bind(super::flag(l.line.price_includes_gst))
            .bind(lt.discount.0)
            .bind(l.line.gst_pct)
            .bind(lt.gst.0)
            .bind(lt.total.0)
            .bind(i as i64)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("invoice_items", &lid, "insert", &json!({"invoice_id": id, "description": l.line.name, "quantity": l.line.qty, "total": lt.total.0})).await?;
    }
    Ok((id, invoice_no, t))
}

/// What taking a payment costs (today's charge_percent and charge_fixed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Fee {
    /// Hundredths of a percent: 1.8 % is 180.
    pub percent: i64,
    /// Paise for each payment.
    pub fixed: i64,
}

impl Fee {
    pub fn on(self, amount: i64) -> i64 {
        if amount <= 0 { 0 } else { ((i128::from(amount) * i128::from(self.percent) + 5_000) / 10_000) as i64 + self.fixed }
    }
}

/// `way`: card | online
pub(crate) async fn fee(tx: &mut Tx, way: &str) -> Result<Fee> {
    Ok(tx.setting(&format!("fee.{way}")).await?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Fees {
    pub card: Fee,
    pub online: Fee,
    /// The online fee is added to payment links. Never to a UPI QR or to cards at the counter: UPI costs the clinic
    /// nothing by law, and banks do not allow passing on what a debit card costs.
    pub patient_pays_online: bool,
}

pub async fn fees(db: &Db) -> Result<Fees> {
    let mut tx = db.begin().await?;
    let patient = tx.setting("fee.online_patient").await?.as_deref() == Some("1");
    Ok(Fees { card: fee(&mut tx, "card").await?, online: fee(&mut tx, "online").await?, patient_pays_online: patient })
}

pub async fn save_fees(tx: &mut Tx, f: &Fees) -> Result<()> {
    if [f.card, f.online].iter().any(|x| !(0..=1_000).contains(&x.percent) || !(0..=10_000).contains(&x.fixed)) {
        return Err(StoreError::Invalid("A fee is at most 10 % and ₹100".into()));
    }
    tx.set_setting("fee.card", &json!(f.card).to_string()).await?;
    tx.set_setting("fee.online", &json!(f.online).to_string()).await?;
    tx.set_setting("fee.online_patient", if f.patient_pays_online { "1" } else { "0" }).await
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

pub struct Paid {
    pub receipt_no: String,
    pub amount: i64,
    pub change: Option<i64>,
}

/// A visit waiting to pay is paid: the patient joins the doctor's line.
async fn let_in(tx: &mut Tx, encounter_id: &str, invoice_no: &str, user_id: &str) -> Result<()> {
    let q = tx.sql("SELECT status, clinic_id FROM encounters WHERE id = ?");
    let visit: Option<(String, String)> = sqlx::query_as(&q).bind(encounter_id).fetch_optional(&mut *tx.tx).await?;
    let Some((status, clinic)) = visit else { return Ok(()) };
    if status != EncounterStatus::Planned.as_str() {
        return Ok(());
    }
    encounters::set_status(tx, encounter_id, EncounterStatus::Arrived, Some(user_id).filter(|u| !u.is_empty())).await?;
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::Doctor),
            clinic_id: Some(&clinic),
            kind: "queue.checked_in",
            title: "Patient checked in".into(),
            body: format!("Paid and waiting. Bill {invoice_no}"),
            action_url: Some("/queue".into()),
            urgent: false,
        },
    )
    .await?;
    Ok(())
}

/// Take one payment for `invoice_ids` (and, when asked, the patient's earlier dues), oldest first. An empty `user_id`:
/// nobody at the clinic took it, the payment gateway did.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pay(
    tx: &mut Tx,
    clinic_id: &str,
    patient_id: Option<&str>,
    invoice_ids: &[String],
    collect_dues: bool,
    p: &PaymentIn,
    user_id: &str,
    source_module: &str,
) -> Result<Paid> {
    pay_first(tx, None, clinic_id, patient_id, invoice_ids, collect_dues, p, user_id, source_module).await
}

/// The same; `first` is settled before the others whatever its date (the fee of an online payment).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pay_first(
    tx: &mut Tx,
    first: Option<&str>,
    clinic_id: &str,
    patient_id: Option<&str>,
    invoice_ids: &[String],
    collect_dues: bool,
    p: &PaymentIn,
    user_id: &str,
    source_module: &str,
) -> Result<Paid> {
    if p.method == Method::Credit {
        return Err(StoreError::Invalid("Use Bill to account for credit".into()));
    }
    if p.method == Method::Online && !user_id.is_empty() {
        return Err(StoreError::Invalid("Online payments are written down by themselves".into()));
    }
    if p.method.needs_reference() && p.reference.as_deref().is_none_or(|r| r.trim().is_empty()) {
        return Err(StoreError::Invalid(format!(
            "Enter the {} reference",
            match p.method {
                Method::Upi => "UPI",
                Method::Bank => "bank transfer",
                _ => "card slip",
            }
        )));
    }
    let mut dues: Vec<Due> = Vec::new();
    for id in invoice_ids {
        let r: (String, i64) = sqlx::query_as(&tx.sql("SELECT visit_date, balance FROM invoices WHERE id = ?")).bind(id).fetch_one(&mut *tx.tx).await?;
        dues.push(Due { invoice_id: id.clone(), visit_date: r.0, balance: Paise(r.1) });
    }
    if collect_dues && let Some(pid) = patient_id {
        let older: Vec<(String, String, i64)> = sqlx::query_as(&tx.sql(
            "SELECT id, visit_date, balance FROM invoices WHERE patient_id = ? AND balance > 0 AND credit_account_id IS NULL AND status IN ('issued', 'partially_paid') AND deleted_at IS NULL",
        ))
        .bind(pid)
        .fetch_all(&mut *tx.tx)
        .await?;
        for (id, d, b) in older {
            if !invoice_ids.contains(&id) {
                dues.push(Due { invoice_id: id, visit_date: d, balance: Paise(b) });
            }
        }
    }
    let due: Paise = dues.iter().map(|d| d.balance).sum();
    let amount = Paise(p.amount.unwrap_or(due.0));
    if amount <= Paise::ZERO {
        return Err(StoreError::Invalid("Nothing to collect".into()));
    }
    // No date sorts before the empty one.
    if let Some(d) = dues.iter_mut().find(|d| Some(d.invoice_id.as_str()) == first) {
        d.visit_date.clear();
    }
    let allocations = billing::allocate(amount, &dues).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let change = match (p.method, p.tendered) {
        (Method::Cash, Some(t)) => Some(billing::change(Paise(t), amount).ok_or_else(|| StoreError::Invalid("Cash given is less than the amount".into()))?.0),
        _ => None,
    };
    // What the bank or the gateway keeps of it, so the reports can show what really arrives.
    let charge = match p.method {
        _ if user_id.is_empty() => fee(tx, "online").await?.on(amount.0),
        Method::Card => fee(tx, "card").await?.on(amount.0),
        _ => 0,
    };
    let receipt_no = tx.issue_number(numbering::RECEIPT, clinic_id).await?;
    let pay_id = clinicflow_domain::new_id();
    // Cash goes into the collector's open drawer.
    let drawer = if p.method == Method::Cash { super::cash::drawer_for(tx, user_id, clinic_id).await? } else { None };
    let account = super::accounts::account_for(tx, p.method.as_str()).await?;
    let q = tx.sql(
        "INSERT INTO payments (id, receipt_no, clinic_id, patient_id, method_code, amount, amount_refunded, charge_amount, tendered, reference, status, source_module, collected_by_user_id, cash_shift_id, payment_account_id, paid_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, ?, 'completed', ?, ?, ?, ?, ?, 1, ?, ?)",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&pay_id)
        .bind(&receipt_no)
        .bind(clinic_id)
        .bind(patient_id)
        .bind(p.method.as_str())
        .bind(amount.0)
        .bind(charge)
        .bind(p.tendered)
        .bind(&p.reference)
        .bind(source_module)
        .bind((!user_id.is_empty()).then_some(user_id))
        .bind(&drawer)
        .bind(&account)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("payments", &pay_id, "insert", &json!({"receipt_no": receipt_no, "method_code": p.method.as_str(), "amount": amount.0})).await?;
    for a in &allocations {
        let aid = clinicflow_domain::new_id();
        let q = tx.sql(
            "INSERT INTO payment_allocations (id, payment_id, invoice_id, amount, refunded_amount, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 0, 1, ?, ?)",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(&aid).bind(&pay_id).bind(&a.invoice_id).bind(a.amount.0).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
        let q = tx.sql(
            "UPDATE invoices SET amount_paid = amount_paid + ?, balance = balance - ?, status = CASE WHEN balance - ? <= 0 THEN 'paid' ELSE 'partially_paid' END, \
             version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(a.amount.0).bind(a.amount.0).bind(a.amount.0).bind(hlc).bind(dev).bind(&a.invoice_id).execute(&mut *tx.tx).await?;
        tx.log("invoices", &a.invoice_id, "update", &json!({"paid_more": a.amount.0})).await?;
        let status: String = sqlx::query_scalar(&tx.sql("SELECT status FROM invoices WHERE id = ?")).bind(&a.invoice_id).fetch_one(&mut *tx.tx).await?;
        if status == "paid" {
            super::payouts::earn(tx, &a.invoice_id).await?;
            let q = tx.sql("SELECT encounter_id, invoice_no FROM invoices WHERE id = ? AND source_module IN ('reception', 'booking')");
            let visit: Option<(Option<String>, String)> = sqlx::query_as(&q).bind(&a.invoice_id).fetch_optional(&mut *tx.tx).await?;
            if let Some((Some(e), no)) = visit {
                let_in(tx, &e, &no, user_id).await?;
            }
        }
    }
    Ok(Paid { receipt_no, amount: amount.0, change })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtraLine {
    pub service_id: String,
    #[serde(default = "one", alias = "qty")]
    pub quantity: i64,
    #[serde(alias = "doctor_id")]
    pub practitioner_id: Option<String>,
}

fn one() -> i64 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct CounterBill {
    pub patient_id: String,
    pub encounter_id: Option<String>,
    /// The encounter's draft invoice whose lines are being billed.
    pub invoice_id: Option<String>,
    /// Lines of the draft to bill (by item id), with quantities as changed at the counter. Lines left out are dropped.
    #[serde(default)]
    pub charges: Vec<ChargeQty>,
    /// Services added at the counter.
    #[serde(default)]
    pub extra: Vec<ExtraLine>,
    /// Health packages added at the counter.
    #[serde(default)]
    pub packages: Vec<PackageLine>,
    #[serde(default)]
    pub discount_pct: i64,
    /// Bill to an insurance or company account instead of the patient.
    pub credit_account_id: Option<String>,
    /// Collect now. `None` leaves the invoice due.
    pub payment: Option<PaymentIn>,
    #[serde(default)]
    pub collect_dues: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PackageLine {
    pub package_id: String,
    #[serde(default, alias = "doctor_id")]
    pub practitioner_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChargeQty {
    pub id: String,
    #[serde(alias = "qty")]
    pub quantity: i64,
}

/// Reception's "Pay" / "Bill to account".
pub async fn counter_bill(tx: &mut Tx, b: &CounterBill, user_id: &str, clinic_id: Option<&str>, is_admin: bool, max_discount_pct: i64) -> Result<InvoiceOut> {
    bill_for(tx, b, user_id, clinic_id, is_admin, max_discount_pct, "reception").await
}

/// The counter bill, made by another desk (`module`: laboratory, radiology…).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn bill_for(
    tx: &mut Tx,
    b: &CounterBill,
    user_id: &str,
    clinic_id: Option<&str>,
    is_admin: bool,
    max_discount_pct: i64,
    module: &'static str,
) -> Result<InvoiceOut> {
    billing::check_discount(b.discount_pct, max_discount_pct, is_admin).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let mut lines = Vec::new();
    for c in &b.charges {
        if c.quantity < 1 {
            return Err(StoreError::Invalid("Quantity must be at least 1".into()));
        }
        let row: Option<DraftLine> = sqlx::query_as(&tx.sql(
            "SELECT it.service_id, it.description, it.unit_price, it.tax_rate, it.practitioner_id, it.invoice_id FROM invoice_items it JOIN invoices i ON i.id = it.invoice_id \
             WHERE it.id = ? AND it.deleted_at IS NULL AND i.status = 'draft'",
        ))
        .bind(&c.id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (sid, name, price, tax, doc, inv) = row.ok_or_else(|| StoreError::Conflict("A line was already billed. Reload the list.".into()))?;
        if b.invoice_id.as_deref() != Some(inv.as_str()) {
            return Err(StoreError::Invalid("Charge is from another visit".into()));
        }
        lines.push(LineIn {
            line: Line { name, unit_price: Paise(price), qty: c.quantity, gst_pct: tax, price_includes_gst: false },
            service_id: sid,
            medicine_id: None,
            batch_id: None,
            practitioner_id: doc,
            health_package_id: None,
        });
    }
    let clinic = match (&b.encounter_id, clinic_id) {
        (Some(e), _) => sqlx::query_scalar::<_, String>(&tx.sql("SELECT clinic_id FROM encounters WHERE id = ?")).bind(e).fetch_one(&mut *tx.tx).await?,
        (None, Some(c)) => c.to_owned(),
        (None, None) => {
            sqlx::query_scalar::<_, String>("SELECT id FROM clinics WHERE status = 'active' AND deleted_at IS NULL ORDER BY code LIMIT 1")
                .fetch_one(&mut *tx.tx)
                .await?
        }
    };
    for e in &b.extra {
        let row: Option<(String, i64, i64)> = sqlx::query_as(&tx.sql(
            "SELECT s.name, COALESCE(sp.price, s.default_price), COALESCE(sp.tax_rate, s.tax_rate) FROM services s \
                 LEFT JOIN service_prices sp ON sp.service_id = s.id AND sp.clinic_id = ? AND sp.is_active = 1 AND sp.deleted_at IS NULL \
                 WHERE s.id = ? AND s.is_active = 1 AND s.deleted_at IS NULL",
        ))
        .bind(&clinic)
        .bind(&e.service_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (name, price, tax) = row.ok_or_else(|| StoreError::Invalid("Unknown service".into()))?;
        lines.push(LineIn {
            line: Line { name, unit_price: Paise(price), qty: e.quantity, gst_pct: tax, price_includes_gst: false },
            service_id: Some(e.service_id.clone()),
            medicine_id: None,
            batch_id: None,
            practitioner_id: e.practitioner_id.clone(),
            health_package_id: None,
        });
    }
    for p in &b.packages {
        lines.extend(super::packages::lines(tx, &p.package_id, &clinic, p.practitioner_id.as_deref()).await?);
    }
    let account = match &b.credit_account_id {
        Some(id) => Some(
            sqlx::query_as::<_, (String, i64)>(&tx.sql("SELECT name, credit_limit FROM credit_accounts WHERE id = ? AND is_active = 1"))
                .bind(id)
                .fetch_optional(&mut *tx.tx)
                .await?
                .ok_or_else(|| StoreError::Invalid("Unknown account".into()))?,
        ),
        None => None,
    };
    let header = Header {
        source_module: module,
        clinic_id: &clinic,
        patient_id: Some(&b.patient_id),
        encounter_id: b.encounter_id.as_deref(),
        credit_account_id: b.credit_account_id.as_deref(),
        discount_pct: b.discount_pct,
        user_id,
    };
    let (invoice_id, invoice_no, t) = issue_invoice(tx, b.invoice_id.as_deref(), &header, &lines).await?;
    if let (Some((name, limit)), Some(id)) = (&account, &b.credit_account_id) {
        let open: i64 = sqlx::query_scalar(&tx.sql(
            "SELECT CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM invoices WHERE credit_account_id = ? AND balance > 0 AND status IN ('issued', 'partially_paid')",
        ))
        .bind(id)
        .fetch_one(&mut *tx.tx)
        .await?;
        if *limit > 0 && open > *limit && !is_admin {
            return Err(StoreError::Conflict(format!("{name} is over its credit limit ({}).", Paise(*limit))));
        }
    }
    for p in &b.packages {
        let on = super::packages::Billed { name: "", patient_id: &b.patient_id, encounter_id: b.encounter_id.as_deref(), invoice_id: &invoice_id, user_id };
        super::packages::order_work(tx, &p.package_id, &clinic, on).await?;
    }
    let mut out = InvoiceOut {
        invoice_id: invoice_id.clone(),
        invoice_no,
        total: t.total.0,
        tax_total: t.gst.0,
        discount_total: t.discount.0,
        rounding: t.round_off.0,
        amount_paid: 0,
        balance: t.total.0,
        receipt_no: None,
        change: None,
        billed_to: account.map(|a| a.0),
    };
    if let (Some(p), None) = (&b.payment, &b.credit_account_id) {
        let paid = pay(tx, &clinic, Some(&b.patient_id), std::slice::from_ref(&invoice_id), b.collect_dues, p, user_id, module).await?;
        let bal: i64 = sqlx::query_scalar(&tx.sql("SELECT balance FROM invoices WHERE id = ?")).bind(&invoice_id).fetch_one(&mut *tx.tx).await?;
        out.amount_paid = paid.amount;
        out.balance = bal;
        out.receipt_no = Some(paid.receipt_no.clone());
        out.change = paid.change;
        queue_receipt(tx, &b.patient_id, &paid.receipt_no, paid.amount).await?;
    }
    // A visit that had to pay first is checked in once its bill is settled (or sent to an account).
    if let Some(e) = &b.encounter_id
        && (out.balance == 0 || out.billed_to.is_some())
    {
        let_in(tx, e, &out.invoice_no, user_id).await?;
    }
    Ok(out)
}

/// Tell the patient their payment came in (WhatsApp template; see patient_messages).
pub(crate) async fn queue_receipt(tx: &mut Tx, patient_id: &str, receipt_no: &str, amount: i64) -> Result<()> {
    let clinic: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM payments WHERE receipt_no = ?")).bind(receipt_no).fetch_optional(&mut *tx.tx).await?;
    super::patient_messages::tell(
        tx,
        super::patient_messages::Tell {
            event: "payment.received",
            patient_id,
            clinic_id: clinic.as_deref(),
            detail: format!("{} (receipt {receipt_no})", Paise(amount)),
            key: receipt_no.to_owned(),
        },
    )
    .await
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct InvoiceSummary {
    pub id: String,
    pub invoice_no: Option<String>,
    pub source_module: String,
    pub patient_name: Option<String>,
    pub total: i64,
    pub amount_paid: i64,
    pub balance: i64,
    pub status: String,
    pub created_at: i64,
}

/// Invoices issued today at a counter (`reception` or `pharmacy`).
pub async fn billed_today(db: &Db, source_module: &str) -> Result<Vec<InvoiceSummary>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT i.id, i.invoice_no, i.source_module, p.full_name AS patient_name, i.total, i.amount_paid, i.balance, i.status, COALESCE(i.issued_at, i.created_at) AS created_at \
         FROM invoices i LEFT JOIN patients p ON p.id = i.patient_id WHERE i.visit_date = ? AND i.source_module = ? AND i.status <> 'draft' AND i.deleted_at IS NULL ORDER BY created_at DESC",
    ))
    .bind(today())
    .bind(source_module)
    .fetch_all(db.pool())
    .await?)
}
