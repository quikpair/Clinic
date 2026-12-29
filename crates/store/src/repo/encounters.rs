//! Check-in, encounters and queue tokens, today's list, and the doctor finishing (today's `encounters`,
//! `encounter_status_history`, `queues`, `queue_tokens`, `practitioners`, `practitioner_clinics`, `prescriptions`).
//! Charges wait on the encounter's draft invoice for the billing counter; medicines go to the pharmacy.

use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::encounter::{EncounterStatus, TokenStatus, step};
use clinicflow_domain::numbering;
use clinicflow_domain::pharmacy::{Dose, qty_for};
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Practitioner {
    pub id: String,
    pub name: String,
    pub speciality: Option<String>,
    pub clinic_id: String,
    pub token_prefix: Option<String>,
    pub consultation_fee: Option<i64>,
}

/// Doctors working at a clinic (or every clinic).
pub async fn practitioners(db: &Db, clinic_id: Option<&str>) -> Result<Vec<Practitioner>> {
    let q = format!(
        "SELECT p.id, p.name, p.speciality, pc.clinic_id, pc.token_prefix, pc.consultation_fee FROM practitioners p \
         JOIN practitioner_clinics pc ON pc.practitioner_id = p.id \
         WHERE p.status = 'active' AND p.deleted_at IS NULL AND pc.is_active = 1 AND pc.deleted_at IS NULL{} ORDER BY p.name",
        if clinic_id.is_some() { " AND pc.clinic_id = ?" } else { "" }
    );
    let sql = db.sql(&q);
    let mut query = sqlx::query_as(&sql);
    if let Some(c) = clinic_id {
        query = query.bind(c.to_owned());
    }
    Ok(query.fetch_all(db.pool()).await?)
}

#[derive(Debug, Clone, Deserialize)]
pub struct CheckIn {
    pub patient_id: String,
    #[serde(alias = "doctor_id")]
    pub practitioner_id: String,
    /// When the doctor works at several clinics; otherwise their clinic.
    pub clinic_id: Option<String>,
    #[serde(default)]
    pub reason: String,
    /// Booked visits that must be paid before check-in wait at the billing counter first (encounter stays planned).
    #[serde(default)]
    pub pay_first: bool,
    /// Services to bill for this visit now. Empty: the consultation is added by itself (doctor's fee at the clinic).
    #[serde(default)]
    pub charges: Vec<ChargeIn>,
    /// A follow-up visit: the doctor's follow-up fee instead of the consultation fee (staff choose, as today).
    #[serde(default)]
    pub follow_up: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChargeIn {
    pub service_id: String,
    #[serde(default = "one")]
    pub qty: i64,
}

fn one() -> i64 {
    1
}

/// One line of today's list.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct EncounterRow {
    pub id: String,
    pub encounter_no: String,
    pub clinic_id: String,
    pub token: Option<String>,
    pub token_status: Option<String>,
    pub status: String,
    pub notes: Option<String>,
    pub visit_date: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub gender: Option<String>,
    #[serde(skip)]
    pub birth_date: Option<String>,
    #[sqlx(skip)]
    pub age: Option<i64>,
    pub flags: String,
    pub practitioner_id: Option<String>,
    pub practitioner_name: Option<String>,
    pub created_at: i64,
}

const ROW: &str = "SELECT e.id, e.encounter_no, e.clinic_id, t.token_no AS token, t.status AS token_status, e.status, e.notes, e.visit_date, \
    p.id AS patient_id, p.full_name AS patient_name, p.mrn, p.gender, p.birth_date, p.flags, d.id AS practitioner_id, d.name AS practitioner_name, e.created_at \
    FROM encounters e JOIN patients p ON p.id = e.patient_id LEFT JOIN practitioners d ON d.id = e.practitioner_id \
    LEFT JOIN queue_tokens t ON t.encounter_id = e.id AND t.deleted_at IS NULL";

fn with_age(mut r: EncounterRow) -> EncounterRow {
    r.age = r.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
    r
}

pub(crate) async fn row(tx: &mut Tx, id: &str) -> Result<EncounterRow> {
    let q = tx.sql(&format!("{ROW} WHERE e.id = ?"));
    Ok(with_age(sqlx::query_as(&q).bind(id).fetch_one(&mut *tx.tx).await?))
}

pub async fn check_in(tx: &mut Tx, c: &CheckIn, user_id: Option<&str>) -> Result<EncounterRow> {
    check_in_billed(tx, c, user_id, None).await
}

/// `paid_bill`: the bill the patient paid while booking; it becomes this visit's bill.
pub(crate) async fn check_in_billed(tx: &mut Tx, c: &CheckIn, user_id: Option<&str>, paid_bill: Option<&str>) -> Result<EncounterRow> {
    let pc: Option<(String, Option<String>, String)> = sqlx::query_as(&tx.sql(
        "SELECT pc.clinic_id, pc.token_prefix, p.name FROM practitioner_clinics pc JOIN practitioners p ON p.id = pc.practitioner_id \
         WHERE pc.practitioner_id = ? AND pc.is_active = 1 AND p.status = 'active' AND (? IS NULL OR pc.clinic_id = ?) ORDER BY pc.clinic_id LIMIT 1",
    ))
    .bind(&c.practitioner_id)
    .bind(&c.clinic_id)
    .bind(&c.clinic_id)
    .fetch_optional(&mut *tx.tx)
    .await?;
    let (clinic_id, prefix, doctor_name) = pc.ok_or_else(|| StoreError::Invalid("Choose a doctor".into()))?;
    let day = today();
    let now = now_ms();
    let id = clinicflow_domain::new_id();
    let encounter_no = tx.issue_number(numbering::ENCOUNTER, &clinic_id).await?;
    // By the desk's choice, or by the clinic's rule.
    let wait = c.pay_first || super::pay_first::on(tx, "visit", &clinic_id).await?;
    let status = if wait { EncounterStatus::Planned } else { EncounterStatus::Arrived };
    let q = tx.sql(
        "INSERT INTO encounters (id, encounter_no, clinic_id, practitioner_id, patient_id, class, type, source, status, priority, visit_date, arrived_at, notes, created_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, 'ambulatory', ?, 'reception', ?, 'normal', ?, ?, ?, ?, ?, 1, ?, ?)",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(&encounter_no)
        .bind(&clinic_id)
        .bind(&c.practitioner_id)
        .bind(&c.patient_id)
        .bind(if c.pay_first { "appointment" } else { "walk_in" })
        .bind(status.as_str())
        .bind(&day)
        .bind((!wait).then_some(now))
        .bind(Some(c.reason.trim()).filter(|s| !s.is_empty()))
        .bind(user_id)
        .bind(now)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log(
        "encounters",
        &id,
        "insert",
        &json!({"encounter_no": encounter_no, "patient_id": c.patient_id, "practitioner_id": c.practitioner_id, "status": status.as_str()}),
    )
    .await?;
    history(tx, &id, None, status, user_id).await?;
    let prefix = prefix.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| numbering::initials(&doctor_name));
    issue_token(tx, &clinic_id, &c.practitioner_id, &prefix, &id, &c.patient_id).await?;
    super::patients::link_clinic(tx, &c.patient_id, &clinic_id).await?;
    if let Some(bill) = paid_bill {
        super::lab::update(tx, "invoices", bill, &[("encounter_id", super::lab::V::T(Some(&id)))]).await?;
    } else if c.charges.is_empty() {
        add_consultation(tx, &id, &clinic_id, &c.practitioner_id, &doctor_name, c.follow_up, user_id).await?;
    } else {
        add_charges(tx, &id, &c.charges, user_id).await?;
    }
    let mut wait = wait;
    if wait && !c.pay_first && !super::pay_first::owes(tx, &id).await? {
        set_status(tx, &id, EncounterStatus::Arrived, user_id).await?;
        wait = false;
    }
    if wait {
        let r = row(tx, &id).await?;
        notifications::notify(
            tx,
            New {
                to: To::Role(Role::Receptionist),
                clinic_id: Some(&clinic_id),
                kind: "billing.ready",
                title: format!("Pay before check-in: {}, {}", r.patient_name, r.token.unwrap_or_default()),
                body: "This visit waits until it is paid.".into(),
                action_url: Some("/billing".into()),
                urgent: false,
            },
        )
        .await?;
    }
    let r = row(tx, &id).await?;
    if let Some(t) = &r.token {
        super::patient_messages::tell(
            tx,
            super::patient_messages::Tell {
                event: "encounter.arrived",
                patient_id: &c.patient_id,
                clinic_id: Some(&clinic_id),
                detail: format!("token {t} with {doctor_name}"),
                key: id.clone(),
            },
        )
        .await?;
    }
    Ok(r)
}

async fn history(tx: &mut Tx, encounter_id: &str, from: Option<EncounterStatus>, to: EncounterStatus, user_id: Option<&str>) -> Result<()> {
    let hid = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO encounter_status_history (id, encounter_id, from_status, to_status, actor_user_id, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&hid)
    .bind(encounter_id)
    .bind(from.map(EncounterStatus::as_str))
    .bind(to.as_str())
    .bind(user_id)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("encounter_status_history", &hid, "insert", &json!({"encounter_id": encounter_id, "to": to.as_str()})).await
}

/// A queue's id, worked out from what it is for.
fn queue_id_of(clinic_id: &str, day: &str, owner: &str) -> String {
    let h = super::auth::token_hash(&format!("queue:{clinic_id}:{day}:{owner}"));
    format!("{}-{}-8{}-8{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// The doctor's queue for today (made on first use), then the next token from a node series (never reused the same day).
async fn issue_token(tx: &mut Tx, clinic_id: &str, practitioner_id: &str, prefix: &str, encounter_id: &str, patient_id: &str) -> Result<String> {
    let day = today();
    let owner = format!("doctor:{practitioner_id}");
    // The same id wherever it is made: a clinic PC and the cloud, apart for an hour, still have one queue.
    let qid = queue_id_of(clinic_id, &day, &owner);
    let (hlc, dev) = (tx.hlc(), tx.device());
    let ins = tx.sql(
        "INSERT INTO queues (id, clinic_id, practitioner_id, type, date, prefix, status, last_sequence, doctor_status, owner_key, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, 'doctor', ?, ?, 'open', 0, 'available', ?, 1, ?, ?) ON CONFLICT (clinic_id, date, owner_key) DO NOTHING",
    );
    let made = sqlx::query(&ins)
        .bind(&qid)
        .bind(clinic_id)
        .bind(practitioner_id)
        .bind(&day)
        .bind(prefix)
        .bind(&owner)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    if made.rows_affected() == 1 {
        tx.log("queues", &qid, "insert", &json!({"clinic_id": clinic_id, "practitioner_id": practitioner_id, "date": day})).await?;
    }
    let (queue_id, prefix, last): (String, String, i64) =
        sqlx::query_as(&tx.sql("SELECT id, prefix, last_sequence FROM queues WHERE clinic_id = ? AND date = ? AND owner_key = ?"))
            .bind(clinic_id)
            .bind(&day)
            .bind(&owner)
            .fetch_one(&mut *tx.tx)
            .await?;
    // Tokens given elsewhere (the cloud, before this PC synced) count too: carry on after the queue's last one.
    let q = tx.sql("SELECT CAST(COALESCE(MAX(sequence), 0) AS BIGINT) FROM queue_tokens WHERE queue_id = ?");
    let given: i64 = sqlx::query_scalar(&q).bind(&queue_id).fetch_one(&mut *tx.tx).await?;
    tx.number_at_least("token", &queue_id, "", last.max(given) + 1).await?;
    let n = tx.next_number("token", &queue_id, "").await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql("UPDATE queues SET last_sequence = CASE WHEN last_sequence < ? THEN ? ELSE last_sequence END, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
    sqlx::query(&q).bind(n).bind(n).bind(hlc).bind(dev).bind(&queue_id).execute(&mut *tx.tx).await?;
    let pad: usize = tx.setting("token.pad").await?.and_then(|p| p.parse().ok()).unwrap_or(2);
    let token_no = numbering::token(&prefix, n, pad);
    let tid = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO queue_tokens (id, queue_id, encounter_id, patient_id, token_no, sequence, priority, status, source, issued_at, called_count, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, 'normal', 'waiting', 'reception', ?, 0, 1, ?, ?)",
    ))
    .bind(&tid)
    .bind(&queue_id)
    .bind(encounter_id)
    .bind(patient_id)
    .bind(&token_no)
    .bind(n)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("queue_tokens", &tid, "insert", &json!({"queue_id": queue_id, "encounter_id": encounter_id, "token_no": token_no})).await?;
    Ok(token_no)
}

/// The encounter's draft invoice (made on first charge): charges wait there for the billing counter.
pub(crate) async fn draft_invoice(tx: &mut Tx, encounter_id: &str, user_id: Option<&str>) -> Result<String> {
    let found: Option<String> = sqlx::query_scalar(
        &tx.sql("SELECT id FROM invoices WHERE encounter_id = ? AND status = 'draft' AND source_module = 'reception' AND deleted_at IS NULL LIMIT 1"),
    )
    .bind(encounter_id)
    .fetch_optional(&mut *tx.tx)
    .await?;
    if let Some(id) = found {
        return Ok(id);
    }
    let (clinic_id, patient_id, day): (String, String, String) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, patient_id, visit_date FROM encounters WHERE id = ?")).bind(encounter_id).fetch_one(&mut *tx.tx).await?;
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO invoices (id, clinic_id, patient_id, source_module, source_type, source_id, encounter_id, visit_date, status, currency, subtotal, discount_total, discount_percent, tax_total, rounding, total, amount_paid, amount_refunded, balance, created_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, 'reception', 'encounter', ?, ?, ?, 'draft', 'INR', 0, 0, 0, 0, 0, 0, 0, 0, 0, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(&clinic_id)
    .bind(&patient_id)
    .bind(encounter_id)
    .bind(encounter_id)
    .bind(&day)
    .bind(user_id)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("invoices", &id, "insert", &json!({"encounter_id": encounter_id, "status": "draft"})).await?;
    Ok(id)
}

/// Put services on the encounter's draft invoice. The price is the clinic's price, else the service's default.
pub(crate) async fn add_charges(tx: &mut Tx, encounter_id: &str, charges: &[ChargeIn], user_id: Option<&str>) -> Result<()> {
    if charges.is_empty() {
        return Ok(());
    }
    let invoice_id = draft_invoice(tx, encounter_id, user_id).await?;
    let (clinic_id, doctor): (String, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, practitioner_id FROM encounters WHERE id = ?")).bind(encounter_id).fetch_one(&mut *tx.tx).await?;
    for ch in charges {
        if ch.qty < 1 {
            return Err(StoreError::Invalid("Quantity must be at least 1".into()));
        }
        let svc: Option<(String, i64, i64, i64)> = sqlx::query_as(&tx.sql(
            "SELECT s.name, COALESCE(sp.price, s.default_price), COALESCE(sp.tax_rate, s.tax_rate), s.is_practitioner_fee FROM services s \
             LEFT JOIN service_prices sp ON sp.service_id = s.id AND sp.clinic_id = ? AND sp.is_active = 1 AND sp.deleted_at IS NULL \
             WHERE s.id = ? AND s.is_active = 1 AND s.deleted_at IS NULL",
        ))
        .bind(&clinic_id)
        .bind(&ch.service_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (name, price, tax, fee) = svc.ok_or_else(|| StoreError::Invalid("Unknown service".into()))?;
        let line = Line {
            service_id: Some(&ch.service_id),
            practitioner_id: if fee == 1 { doctor.as_deref() } else { None },
            description: &name,
            quantity: ch.qty,
            unit_price: price,
            tax_rate: tax,
        };
        insert_line(tx, &invoice_id, &line).await?;
    }
    Ok(())
}

struct Line<'a> {
    service_id: Option<&'a str>,
    practitioner_id: Option<&'a str>,
    description: &'a str,
    quantity: i64,
    unit_price: i64,
    tax_rate: i64,
}

async fn insert_line(tx: &mut Tx, invoice_id: &str, l: &Line<'_>) -> Result<()> {
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO invoice_items (id, invoice_id, service_id, practitioner_id, description, quantity, unit_price, price_includes_tax, discount, tax_rate, tax_amount, total, sort, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 0, 0, ?, 0, 0, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(invoice_id)
    .bind(l.service_id)
    .bind(l.practitioner_id)
    .bind(l.description)
    .bind(l.quantity)
    .bind(l.unit_price)
    .bind(l.tax_rate)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("invoice_items", &id, "insert", &json!({"invoice_id": invoice_id, "service_id": l.service_id, "quantity": l.quantity})).await
}

/// The consultation for a check-in, as today's ClinicFlow does it (AppointmentFees): the doctor's fee at this clinic
/// (the follow-up fee for a follow-up visit), else the clinic's price of the CONSULT service. A zero fee adds nothing.
/// The consultation as a line of a bill.
pub(crate) struct Consultation {
    pub service_id: Option<String>,
    pub description: String,
    pub amount: i64,
    pub tax_rate: i64,
}

/// What a doctor asks for a visit at a clinic: their own fee, else the price of the CONSULT service. None: free.
pub(crate) async fn consultation(
    db: &Db,
    conn: &mut sqlx::AnyConnection,
    clinic_id: &str,
    doctor: &str,
    doctor_name: &str,
    follow_up: bool,
) -> Result<Option<Consultation>> {
    let (fee, follow_fee): (Option<i64>, Option<i64>) = sqlx::query_as(
        &db.sql("SELECT consultation_fee, follow_up_fee FROM practitioner_clinics WHERE practitioner_id = ? AND clinic_id = ? AND deleted_at IS NULL"),
    )
    .bind(doctor)
    .bind(clinic_id)
    .fetch_optional(&mut *conn)
    .await?
    .unwrap_or((None, None));
    let svc: Option<(String, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT s.id, COALESCE(sp.price, s.default_price), COALESCE(sp.tax_rate, s.tax_rate) FROM services s \
         LEFT JOIN service_prices sp ON sp.service_id = s.id AND sp.clinic_id = ? AND sp.is_active = 1 AND sp.deleted_at IS NULL \
         WHERE s.code = 'CONSULT' AND s.is_active = 1 AND s.deleted_at IS NULL",
    ))
    .bind(clinic_id)
    .fetch_optional(&mut *conn)
    .await?;
    let amount = match (follow_up, follow_fee) {
        (true, Some(f)) => f,
        _ => fee.or(svc.as_ref().map(|s| s.1)).unwrap_or(0),
    };
    Ok((amount > 0).then(|| Consultation {
        tax_rate: svc.as_ref().map(|s| s.2).unwrap_or(0),
        service_id: svc.map(|s| s.0),
        description: format!("{} — {doctor_name}", if follow_up { "Follow-up consultation" } else { "Consultation" }),
        amount,
    }))
}

async fn add_consultation(
    tx: &mut Tx,
    encounter_id: &str,
    clinic_id: &str,
    doctor: &str,
    doctor_name: &str,
    follow_up: bool,
    user_id: Option<&str>,
) -> Result<()> {
    let db = tx.db().clone();
    let Some(c) = consultation(&db, &mut tx.tx, clinic_id, doctor, doctor_name, follow_up).await? else { return Ok(()) };
    let invoice_id = draft_invoice(tx, encounter_id, user_id).await?;
    let line = Line {
        service_id: c.service_id.as_deref(),
        practitioner_id: Some(doctor),
        description: &c.description,
        quantity: 1,
        unit_price: c.amount,
        tax_rate: c.tax_rate,
    };
    insert_line(tx, &invoice_id, &line).await
}

pub async fn today_list(db: &Db, practitioner_id: Option<&str>) -> Result<Vec<EncounterRow>> {
    let q = format!(
        "{ROW} WHERE e.visit_date = ? AND e.deleted_at IS NULL{} ORDER BY e.created_at",
        if practitioner_id.is_some() { " AND e.practitioner_id = ?" } else { "" }
    );
    let sql = db.sql(&q);
    let mut query = sqlx::query_as(&sql).bind(today());
    if let Some(d) = practitioner_id {
        query = query.bind(d.to_owned());
    }
    let rows: Vec<EncounterRow> = query.fetch_all(db.pool()).await?;
    Ok(rows.into_iter().map(with_age).collect())
}

pub async fn get(db: &Db, id: &str) -> Result<EncounterRow> {
    let r: EncounterRow = sqlx::query_as(&db.sql(&format!("{ROW} WHERE e.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    Ok(with_age(r))
}

/// Move an encounter one allowed step, stamp its times, keep its token in step, and record the history.
pub async fn set_status(tx: &mut Tx, encounter_id: &str, to: EncounterStatus, user_id: Option<&str>) -> Result<()> {
    let cur: Option<String> = sqlx::query_scalar(&tx.sql("SELECT status FROM encounters WHERE id = ?")).bind(encounter_id).fetch_optional(&mut *tx.tx).await?;
    let from = cur.as_deref().and_then(EncounterStatus::parse).ok_or(StoreError::NotFound)?;
    step(from, to).map_err(|e| StoreError::Conflict(e.to_string()))?;
    let column = match to {
        EncounterStatus::Arrived => Some("arrived_at"),
        EncounterStatus::InProgress => Some("started_at"),
        EncounterStatus::Finished | EncounterStatus::Cancelled => Some("ended_at"),
        _ => None,
    };
    let stamp = column.map(|c| format!(", {c} = ?")).unwrap_or_default();
    let q = tx.sql(&format!("UPDATE encounters SET status = ?{stamp}, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q).bind(to.as_str());
    if column.is_some() {
        query = query.bind(now_ms());
    }
    query.bind(hlc).bind(dev).bind(encounter_id).execute(&mut *tx.tx).await?;
    tx.log("encounters", encounter_id, "update", &json!({"status": to.as_str()})).await?;
    history(tx, encounter_id, Some(from), to, user_id).await?;
    let token = match to {
        EncounterStatus::InProgress => Some((TokenStatus::InConsultation, "started_at")),
        EncounterStatus::Finished => Some((TokenStatus::Completed, "completed_at")),
        EncounterStatus::Cancelled => Some((TokenStatus::Cancelled, "completed_at")),
        _ => None,
    };
    if let Some((ts, col)) = token {
        let q = tx.sql(&format!(
            "UPDATE queue_tokens SET status = ?, {col} = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE encounter_id = ? AND deleted_at IS NULL"
        ));
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(ts.as_str()).bind(now_ms()).bind(hlc).bind(dev).bind(encounter_id).execute(&mut *tx.tx).await?;
        tx.log("queue_tokens", encounter_id, "update", &json!({"encounter_id": encounter_id, "status": ts.as_str()})).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Finish {
    #[serde(default)]
    pub charges: Vec<ChargeIn>,
    #[serde(default)]
    pub medicines: Vec<MedicineIn>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MedicineIn {
    /// From the medicine list; `None` when the doctor typed one that is not in it ("Written as typed").
    pub medicine_id: Option<String>,
    #[serde(alias = "written_as")]
    pub medicine_name: String,
    #[serde(default)]
    pub morning: i64,
    #[serde(default)]
    pub noon: i64,
    #[serde(default)]
    pub night: i64,
    #[serde(default, alias = "days")]
    pub duration_days: i64,
    #[serde(default)]
    pub instructions: String,
}

/// The doctor taps Finish: charges go to reception's "Ready to bill", medicines to an issued prescription and a
/// pharmacy order.
pub async fn finish(tx: &mut Tx, encounter_id: &str, f: &Finish, user_id: Option<&str>) -> Result<()> {
    let r = row(tx, encounter_id).await?;
    let status = EncounterStatus::parse(&r.status).ok_or(StoreError::NotFound)?;
    if matches!(status, EncounterStatus::Arrived | EncounterStatus::Triaged) {
        set_status(tx, encounter_id, EncounterStatus::InProgress, user_id).await?;
    }
    set_status(tx, encounter_id, EncounterStatus::Finished, user_id).await?;
    add_charges(tx, encounter_id, &f.charges, user_id).await?;
    let token = r.token.clone().unwrap_or_default();
    if !f.medicines.is_empty() {
        prescribe(tx, &r, &f.medicines).await?;
        notifications::notify(
            tx,
            New {
                to: To::Role(Role::Pharmacist),
                clinic_id: Some(&r.clinic_id),
                kind: "pharmacy.prescription",
                title: format!("New prescription: {}, {token}", r.patient_name),
                body: format!("{} medicines", f.medicines.len()),
                action_url: Some("/pharmacy".into()),
                urgent: false,
            },
        )
        .await?;
    }
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::Receptionist),
            clinic_id: Some(&r.clinic_id),
            kind: "billing.ready",
            title: format!("Ready to bill: {}, {token}", r.patient_name),
            body: "Doctor finished.".into(),
            action_url: Some("/billing".into()),
            urgent: false,
        },
    )
    .await
}

async fn prescribe(tx: &mut Tx, r: &EncounterRow, medicines: &[MedicineIn]) -> Result<()> {
    let now = now_ms();
    let rx = clinicflow_domain::new_id();
    let no = tx.issue_number(numbering::PRESCRIPTION, &r.clinic_id).await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO prescriptions (id, clinic_id, patient_id, encounter_id, practitioner_id, prescription_no, status, issued_at, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, 'active', ?, ?, 1, ?, ?)",
    ))
    .bind(&rx)
    .bind(&r.clinic_id)
    .bind(&r.patient_id)
    .bind(&r.id)
    .bind(&r.practitioner_id)
    .bind(&no)
    .bind(now)
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await
    .map_err(|e| {
        let e = StoreError::from(e);
        if e.is_unique_violation() { StoreError::Conflict("This visit already has a prescription".into()) } else { e }
    })?;
    tx.log("prescriptions", &rx, "insert", &json!({"encounter_id": r.id, "prescription_no": no})).await?;
    let order = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO pharmacy_orders (id, clinic_id, patient_id, encounter_id, prescription_id, status, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 'pending', ?, 1, ?, ?)",
    ))
    .bind(&order)
    .bind(&r.clinic_id)
    .bind(&r.patient_id)
    .bind(&r.id)
    .bind(&rx)
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("pharmacy_orders", &order, "insert", &json!({"prescription_id": rx, "status": "pending"})).await?;
    for (i, m) in medicines.iter().enumerate() {
        let name = m.medicine_name.trim();
        if name.is_empty() {
            return Err(StoreError::Invalid("A medicine has no name".into()));
        }
        let dose = Dose { morning: m.morning.clamp(0, 9) as u8, noon: m.noon.clamp(0, 9) as u8, night: m.night.clamp(0, 9) as u8 };
        let frequency = format!("{}-{}-{}", dose.morning, dose.noon, dose.night);
        let qty = qty_for(dose, m.duration_days);
        let iid = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql(
            "INSERT INTO prescription_items (id, prescription_id, medicine_id, medicine_name, frequency, duration_days, quantity, instructions, sort, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
        ))
        .bind(&iid)
        .bind(&rx)
        .bind(&m.medicine_id)
        .bind(name)
        .bind(&frequency)
        .bind(m.duration_days)
        .bind(qty)
        .bind(&m.instructions)
        .bind(i as i64)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("prescription_items", &iid, "insert", &serde_json::to_value(m).unwrap_or_default()).await?;
        let oid = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql(
            "INSERT INTO pharmacy_order_items (id, pharmacy_order_id, prescription_item_id, medicine_id, display, directions, quantity, dispensed_quantity, status, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 0, 'pending', 1, ?, ?)",
        ))
        .bind(&oid)
        .bind(&order)
        .bind(&iid)
        .bind(&m.medicine_id)
        .bind(name)
        .bind(format!("{frequency} × {} days. {}", m.duration_days, m.instructions).trim().to_owned())
        .bind(qty)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("pharmacy_order_items", &oid, "insert", &json!({"pharmacy_order_id": order, "display": name, "quantity": qty})).await?;
    }
    Ok(())
}

/// Active clinics (a single-clinic tenant maps its WhatsApp number to the clinic automatically).
pub async fn clinic_ids(db: &Db) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT id FROM clinics WHERE status = 'active' AND deleted_at IS NULL").fetch_all(db.pool()).await?)
}
