//! A patient's record beyond registration (mock-up docs/mockups/patients-doctors.html): search cards, possible
//! duplicates, details, other numbers and contacts, family, documents, visits, bills, merge, archive and who opened.
//! Tables follow today's ClinicFlow: patient_contacts, patient_relationships, documents, patient_documents,
//! patient_merges; plus patient_access_log for the "Who opened" tab.

use super::lab::{V, insert, update as change};
use super::patients::{self, NewPatient, Patient, address_json, age_on, normalize_phone, shown_name};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- relationships (FHIR v3 RoleCode, as today)

pub const RELATIONSHIPS: [(&str, &str); 12] = [
    ("MTH", "Mother"),
    ("FTH", "Father"),
    ("SPS", "Spouse"),
    ("CHILD", "Child"),
    ("PRN", "Parent"),
    ("SIB", "Sibling"),
    ("GRPRN", "Grandparent"),
    ("GRNDCHILD", "Grandchild"),
    ("GUARD", "Guardian"),
    ("FAMMEMB", "Family"),
    ("FRND", "Friend"),
    ("O", "Other"),
];

pub fn relationship_label(code: &str) -> &'static str {
    RELATIONSHIPS.iter().find(|(c, _)| *c == code).map(|(_, l)| *l).unwrap_or("Family")
}

/// What the patient is to the related person, when the related person is `code` to the patient.
fn inverse(code: &str) -> &'static str {
    match code {
        "MTH" | "FTH" | "PRN" => "CHILD",
        "CHILD" => "PRN",
        "GRPRN" => "GRNDCHILD",
        "GRNDCHILD" => "GRPRN",
        "SPS" => "SPS",
        "SIB" => "SIB",
        "FRND" => "FRND",
        "FAMMEMB" => "FAMMEMB",
        _ => "O",
    }
}

fn stamp(tx: &Tx) -> (i64, String) {
    (tx.hlc(), tx.device())
}

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

// ---------------------------------------------------------------- who opened

/// One line in the record's "Who opened" tab (open, change, document, merge…).
pub async fn log_access(db: &Db, patient_id: &str, user_id: Option<&str>, action: &str, detail: Option<&str>) -> Result<()> {
    let mut tx = db.begin().await?;
    log_in(&mut tx, patient_id, user_id, action, detail).await?;
    tx.commit().await
}

pub(crate) async fn log_in(tx: &mut Tx, patient_id: &str, user_id: Option<&str>, action: &str, detail: Option<&str>) -> Result<()> {
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(tx);
    sqlx::query(&tx.sql(
        "INSERT INTO patient_access_log (id, patient_id, user_id, action, detail, at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(patient_id)
    .bind(user_id)
    .bind(action)
    .bind(detail)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patient_access_log", &id, "insert", &json!({"patient_id": patient_id, "action": action})).await
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Access {
    pub action: String,
    pub detail: Option<String>,
    pub at: i64,
    pub user_name: Option<String>,
}

pub async fn access_log(db: &Db, patient_id: &str) -> Result<Vec<Access>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT a.action, a.detail, a.at, u.name AS user_name FROM patient_access_log a LEFT JOIN users u ON u.id = a.user_id \
         WHERE a.patient_id = ? AND a.deleted_at IS NULL ORDER BY a.at DESC LIMIT 200",
    ))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?)
}

// ---------------------------------------------------------------- search cards

/// A search result: the patient, the clinics they visit, the last visit and how they are family to another result.
#[derive(Debug, Clone, Serialize)]
pub struct Card {
    #[serde(flatten)]
    pub patient: Patient,
    pub clinics: Vec<String>,
    pub last_visit_at: Option<i64>,
    /// "Spouse of Ahmed K", when the other person is in the same list.
    pub relation: Option<String>,
    /// The name given to everyone on this phone ("Khan family").
    pub phone_label: Option<String>,
}

pub async fn cards(db: &Db, list: Vec<Patient>) -> Result<Vec<Card>> {
    let mut out = Vec::new();
    let ids: Vec<String> = list.iter().map(|p| p.id.clone()).collect();
    for p in &list {
        let visits: Vec<(String, Option<i64>)> = sqlx::query_as(&db.sql(
            "SELECT c.name, pc.last_visit_at FROM patient_clinics pc JOIN clinics c ON c.id = pc.clinic_id WHERE pc.patient_id = ? AND pc.deleted_at IS NULL ORDER BY pc.last_visit_at DESC",
        ))
        .bind(&p.id)
        .fetch_all(db.pool())
        .await?;
        let rels: Vec<(String, String)> =
            sqlx::query_as(&db.sql("SELECT patient_id, relationship FROM patient_relationships WHERE related_patient_id = ? AND deleted_at IS NULL"))
                .bind(&p.id)
                .fetch_all(db.pool())
                .await?;
        let relation = rels
            .iter()
            .find(|(other, _)| ids.contains(other) && *other != p.id)
            .and_then(|(other, code)| list.iter().find(|x| &x.id == other).map(|o| format!("{} of {}", relationship_label(code), o.name)));
        out.push(Card {
            last_visit_at: visits.iter().filter_map(|v| v.1).max(),
            clinics: visits.into_iter().map(|v| v.0).collect(),
            relation,
            phone_label: phone_label(db, p.phone.as_deref()).await?,
            patient: p.clone(),
        });
    }
    Ok(out)
}

/// The name given to a phone that a family shares.
pub async fn phone_label(db: &Db, phone: Option<&str>) -> Result<Option<String>> {
    let Some(phone) = phone else { return Ok(None) };
    let q = "SELECT label FROM contact_groups WHERE phone_e164 = ? AND deleted_at IS NULL ORDER BY updated_at DESC LIMIT 1";
    Ok(sqlx::query_scalar(&db.sql(q)).bind(phone).fetch_optional(db.pool()).await?)
}

/// Name the phone this patient uses, or take the name away with an empty one.
pub async fn name_phone(db: &Db, patient_id: &str, label: &str, user: Option<&str>) -> Result<()> {
    let d = details(db, patient_id).await?;
    let phone = d.phone_e164.ok_or_else(|| StoreError::Invalid("This patient has no phone number".into()))?;
    let label = label.trim();
    if label.chars().count() > 120 {
        return Err(StoreError::Invalid("Keep the name under 120 letters".into()));
    }
    let mut tx = db.begin().await?;
    // Two computers may each have named it while offline: all of them take the new name.
    let had: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM contact_groups WHERE phone_e164 = ?")).bind(&phone).fetch_all(&mut *tx.tx).await?;
    if had.is_empty() && !label.is_empty() {
        insert(&mut tx, "contact_groups", &clinicflow_domain::new_id(), &[("phone_e164", V::T(Some(&phone))), ("label", V::T(Some(label)))]).await?;
    }
    for id in &had {
        if label.is_empty() {
            change(&mut tx, "contact_groups", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
        } else {
            change(&mut tx, "contact_groups", id, &[("label", V::T(Some(label))), ("deleted_at", V::N(None))]).await?;
        }
    }
    log_in(&mut tx, patient_id, user, "change", Some("Family name on this phone")).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- possible duplicates

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MatchQuery {
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub given_name: Option<String>,
    #[serde(default)]
    pub family_name: Option<String>,
    #[serde(default)]
    pub birth_date: Option<String>,
    #[serde(default)]
    pub age: Option<i64>,
    #[serde(default)]
    pub gender: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Match {
    pub patient: Patient,
    /// same_phone, same_name, similar_name, same_birth_date, similar_age, different_gender (today's reason keys).
    pub reasons: Vec<&'static str>,
}

/// "This person may already be registered": by phone, name, date of birth and gender together. Never merges.
pub async fn matches(db: &Db, q: &MatchQuery) -> Result<Vec<Match>> {
    let name = [clean(&q.given_name), clean(&q.family_name)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let name = if name.is_empty() { clean(&q.name).unwrap_or_default() } else { name };
    let lname = name.to_lowercase();
    let first = lname.split_whitespace().next().unwrap_or("").to_owned();
    let phone = clean(&q.phone).map(|p| normalize_phone(&p)).filter(|p| p.len() > 8);
    let mut found: Vec<Patient> = Vec::new();
    if let Some(p) = &phone {
        found.extend(patients::by_phone(db, p).await?);
    }
    if first.chars().count() >= 3 {
        for p in patients::search(db, &first, 30).await? {
            if !found.iter().any(|f| f.id == p.id) {
                found.push(p);
            }
        }
    }
    let birth = clean(&q.birth_date);
    let age = birth.as_deref().and_then(|b| age_on(b, &today())).or(q.age);
    let gender = q.gender.as_deref().and_then(patients::gender);
    let mut out = Vec::new();
    for p in found {
        let mut reasons = Vec::new();
        let same_phone = phone.is_some() && p.phone == phone;
        if same_phone {
            reasons.push("same_phone");
        }
        let pname = p.name.to_lowercase();
        let same_name = !lname.is_empty() && pname == lname;
        let similar = !same_name && !first.is_empty() && pname.split_whitespace().next() == Some(first.as_str());
        if same_name {
            reasons.push("same_name");
        } else if similar {
            reasons.push("similar_name");
        }
        let same_birth = birth.is_some() && p.birth_date == birth;
        if same_birth {
            reasons.push("same_birth_date");
        } else if let (Some(a), Some(b)) = (age, p.age)
            && (a - b).abs() <= 2
        {
            reasons.push("similar_age");
        }
        if let (Some(g), Some(pg)) = (gender, p.gender.as_deref())
            && g != pg
            && g != "unknown"
            && pg != "unknown"
        {
            reasons.push("different_gender");
        }
        let close = reasons.iter().any(|r| *r == "same_birth_date" || *r == "similar_age");
        let likely = same_name || (similar && (close || same_phone)) || (same_phone && close);
        if likely && !reasons.contains(&"different_gender") {
            out.push(Match { patient: p, reasons });
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.reasons.len()));
    out.truncate(5);
    Ok(out)
}

// ---------------------------------------------------------------- the record

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Details {
    pub id: String,
    pub mrn: String,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub full_name: String,
    pub name_status: String,
    pub gender: Option<String>,
    pub birth_date: Option<String>,
    pub birth_date_estimated: i64,
    pub phone_e164: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub preferred_language: String,
    pub flags: String,
    pub status: String,
    pub merged_into_id: Option<String>,
    pub registered_clinic_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Identifier {
    pub system: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Contact {
    pub id: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ClinicVisit {
    pub clinic_id: String,
    pub name: String,
    pub first_visit_at: Option<i64>,
    pub last_visit_at: Option<i64>,
    pub local_file_no: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FamilyMember {
    pub id: String,
    pub relationship: String,
    pub label: &'static str,
    pub patient_id: Option<String>,
    pub mrn: Option<String>,
    pub name: String,
    pub phone: Option<String>,
    pub shares_phone: bool,
    pub emergency: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Money {
    pub billed: i64,
    pub paid: i64,
    pub due: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Record {
    pub patient: Details,
    /// The patient's name as staff see it ("Unknown Patient" when not known).
    pub name: String,
    pub age: Option<i64>,
    /// Address parts from the JSON.
    pub address: BTreeMap<String, String>,
    pub identifiers: Vec<Identifier>,
    pub contacts: Vec<Contact>,
    pub clinics: Vec<ClinicVisit>,
    pub family: Vec<FamilyMember>,
    /// Others on the same phone who are not linked as family.
    pub same_phone: Vec<Patient>,
    /// The name given to everyone on this phone.
    pub phone_label: Option<String>,
    /// Possible duplicates (Compare / Merge / Not the same).
    pub duplicates: Vec<Match>,
    pub money: Money,
    /// Set when the record asked for was merged into this one: its MRN.
    pub merged_from: Option<String>,
}

const DETAIL_COLS: &str = "id, mrn, given_name, family_name, full_name, name_status, gender, birth_date, birth_date_estimated, phone_e164, email, address, \
    preferred_language, flags, status, merged_into_id, registered_clinic_id, created_at";

async fn details(db: &Db, id: &str) -> Result<Details> {
    sqlx::query_as(&db.sql(&format!("SELECT {DETAIL_COLS} FROM patients WHERE id = ? AND deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)
}

/// The record for `id`; a merged record opens the one it was merged into.
pub async fn record(db: &Db, id: &str) -> Result<Record> {
    let mut d = details(db, id).await?;
    let mut merged_from = None;
    for _ in 0..5 {
        match d.merged_into_id.clone() {
            Some(t) if d.status == "merged" => {
                merged_from.get_or_insert(d.mrn.clone());
                d = details(db, &t).await?;
            }
            _ => break,
        }
    }
    let pid = d.id.clone();
    let identifiers: Vec<Identifier> = sqlx::query_as(&db.sql(
        "SELECT system, value FROM patient_identifiers WHERE patient_id = ? AND deleted_at IS NULL AND NOT (system = 'mrn' AND is_primary = 1) ORDER BY system",
    ))
    .bind(&pid)
    .fetch_all(db.pool())
    .await?;
    let contacts: Vec<Contact> = sqlx::query_as(
        &db.sql("SELECT id, type, value, label FROM patient_contacts WHERE patient_id = ? AND deleted_at IS NULL ORDER BY is_primary DESC, value"),
    )
    .bind(&pid)
    .fetch_all(db.pool())
    .await?;
    let clinics: Vec<ClinicVisit> = sqlx::query_as(&db.sql(
        "SELECT pc.clinic_id, c.name, pc.first_visit_at, pc.last_visit_at, pc.local_file_no FROM patient_clinics pc JOIN clinics c ON c.id = pc.clinic_id \
         WHERE pc.patient_id = ? AND pc.deleted_at IS NULL ORDER BY pc.last_visit_at DESC",
    ))
    .bind(&pid)
    .fetch_all(db.pool())
    .await?;
    let family = family(db, &pid, d.phone_e164.as_deref()).await?;
    let same_phone: Vec<Patient> = match &d.phone_e164 {
        Some(p) => {
            patients::by_phone(db, p).await?.into_iter().filter(|x| x.id != pid && !family.iter().any(|f| f.patient_id.as_deref() == Some(&x.id))).collect()
        }
        None => Vec::new(),
    };
    let not_same: Vec<String> =
        sqlx::query_scalar(&db.sql("SELECT value FROM patient_identifiers WHERE patient_id = ? AND system = 'not_duplicate_of' AND deleted_at IS NULL"))
            .bind(&pid)
            .fetch_all(db.pool())
            .await
            .unwrap_or_default();
    let q = MatchQuery {
        phone: d.phone_e164.clone(),
        given_name: d.given_name.clone(),
        family_name: d.family_name.clone(),
        birth_date: d.birth_date.clone(),
        gender: d.gender.clone(),
        ..Default::default()
    };
    let duplicates = if d.name_status == "unknown" {
        Vec::new()
    } else {
        matches(db, &q)
            .await?
            .into_iter()
            .filter(|m| {
                m.patient.id != pid
                    && !family.iter().any(|f| f.patient_id.as_deref() == Some(&m.patient.id))
                    && !not_same.iter().any(|n| n.starts_with(&m.patient.id))
            })
            .filter(|m| m.reasons.iter().any(|r| *r == "same_name" || *r == "same_birth_date"))
            .collect()
    };
    let money: (Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(&db.sql(
        "SELECT CAST(COALESCE(SUM(total), 0) AS BIGINT), CAST(COALESCE(SUM(amount_paid), 0) AS BIGINT), CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM invoices WHERE patient_id = ? AND deleted_at IS NULL AND status <> 'void' AND status <> 'draft'",
    ))
    .bind(&pid)
    .fetch_one(db.pool())
    .await?;
    let address = d
        .address
        .as_deref()
        .and_then(|a| serde_json::from_str::<BTreeMap<String, Value>>(a).ok())
        .map(|m| m.into_iter().filter_map(|(k, v)| v.as_str().filter(|s| !s.is_empty()).map(|s| (k, s.to_owned()))).collect())
        .unwrap_or_default();
    Ok(Record {
        name: shown_name(&d.full_name),
        age: d.birth_date.as_deref().and_then(|b| age_on(b, &today())),
        address,
        identifiers,
        contacts,
        clinics,
        family,
        same_phone,
        phone_label: phone_label(db, d.phone_e164.as_deref()).await?,
        duplicates,
        money: Money { billed: money.0.unwrap_or(0), paid: money.1.unwrap_or(0), due: money.2.unwrap_or(0) },
        merged_from,
        patient: d,
    })
}

async fn family(db: &Db, pid: &str, phone: Option<&str>) -> Result<Vec<FamilyMember>> {
    #[derive(sqlx::FromRow)]
    struct Rel {
        id: String,
        relationship: String,
        related_patient_id: Option<String>,
        related_name: Option<String>,
        related_phone_e164: Option<String>,
        is_emergency_contact: i64,
        mrn: Option<String>,
        full_name: Option<String>,
        phone_e164: Option<String>,
    }
    let rows: Vec<Rel> = sqlx::query_as(&db.sql(
        "SELECT r.id, r.relationship, r.related_patient_id, r.related_name, r.related_phone_e164, r.is_emergency_contact, p.mrn, p.full_name, p.phone_e164 \
         FROM patient_relationships r LEFT JOIN patients p ON p.id = r.related_patient_id WHERE r.patient_id = ? AND r.deleted_at IS NULL ORDER BY r.updated_at",
    ))
    .bind(pid)
    .fetch_all(db.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let their_phone = r.phone_e164.clone().or(r.related_phone_e164.clone());
            FamilyMember {
                label: relationship_label(&r.relationship),
                shares_phone: phone.is_some() && their_phone.as_deref() == phone,
                emergency: r.is_emergency_contact == 1,
                name: match (&r.full_name, &r.related_name) {
                    (Some(n), _) => shown_name(n),
                    (None, Some(n)) => n.clone(),
                    _ => String::new(),
                },
                id: r.id,
                relationship: r.relationship,
                patient_id: r.related_patient_id,
                mrn: r.mrn,
                phone: their_phone,
            }
        })
        .collect())
}

// ---------------------------------------------------------------- visits and bills tabs

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Visit {
    pub id: String,
    pub encounter_no: String,
    pub visit_date: String,
    pub status: String,
    pub clinic: Option<String>,
    pub doctor: Option<String>,
}

pub async fn visits(db: &Db, pid: &str) -> Result<Vec<Visit>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT e.id, e.encounter_no, e.visit_date, e.status, c.name AS clinic, p.name AS doctor FROM encounters e \
         LEFT JOIN clinics c ON c.id = e.clinic_id LEFT JOIN practitioners p ON p.id = e.practitioner_id \
         WHERE e.patient_id = ? AND e.deleted_at IS NULL ORDER BY e.visit_date DESC, e.created_at DESC LIMIT 200",
    ))
    .bind(pid)
    .fetch_all(db.pool())
    .await?)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Bill {
    pub id: String,
    pub invoice_no: Option<String>,
    pub visit_date: String,
    pub status: String,
    pub total: i64,
    pub amount_paid: i64,
    pub balance: i64,
    pub clinic: Option<String>,
}

pub async fn bills(db: &Db, pid: &str) -> Result<Vec<Bill>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT i.id, i.invoice_no, i.visit_date, i.status, i.total, i.amount_paid, i.balance, c.name AS clinic FROM invoices i \
         LEFT JOIN clinics c ON c.id = i.clinic_id WHERE i.patient_id = ? AND i.deleted_at IS NULL AND i.status <> 'draft' \
         ORDER BY i.visit_date DESC, i.created_at DESC LIMIT 200",
    ))
    .bind(pid)
    .fetch_all(db.pool())
    .await?)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct StatementBill {
    pub invoice_no: Option<String>,
    pub visit_date: String,
    pub total: i64,
    pub paid: i64,
    pub given_back: i64,
    pub balance: i64,
    /// The insurance or company it was billed to: that part is not the patient's to pay.
    pub account: Option<String>,
    #[serde(skip)]
    pub id: String,
    #[sqlx(skip)]
    pub items: Vec<String>,
}

/// Money received (or given back, below zero).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct StatementMoney {
    pub at: i64,
    pub no: String,
    pub method: String,
    pub amount: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Statement {
    pub head: super::clinical::Letterhead,
    pub from: String,
    pub to: String,
    pub name: String,
    pub mrn: String,
    pub bills: Vec<StatementBill>,
    pub money: Vec<StatementMoney>,
    pub billed: i64,
    pub paid: i64,
    pub given_back: i64,
    /// Still to be paid by the patient on these bills.
    pub due: i64,
}

/// Bills by visit day, and money by the day it moved, oldest first. Drafts and voided bills are left out.
pub async fn statement(db: &Db, pid: &str, from: &str, to: &str, clinic_id: &str) -> Result<Statement> {
    let ok = clinicflow_domain::lab::days_between(from, to).is_some_and(|d| (0..=1100).contains(&d)) && from.len() == 10 && to.len() == 10;
    if !ok {
        return Err(StoreError::Invalid("Choose the dates (up to 3 years)".into()));
    }
    let d = details(db, pid).await?;
    let mut bills: Vec<StatementBill> = sqlx::query_as(&db.sql(
        "SELECT i.id, i.invoice_no, i.visit_date, i.total, i.amount_paid AS paid, i.amount_refunded AS given_back, i.balance, a.name AS account FROM invoices i \
         LEFT JOIN credit_accounts a ON a.id = i.credit_account_id WHERE i.patient_id = ? AND i.deleted_at IS NULL AND i.status NOT IN ('draft', 'void') \
         AND i.visit_date >= ? AND i.visit_date <= ? ORDER BY i.visit_date, i.created_at",
    ))
    .bind(pid)
    .bind(from)
    .bind(to)
    .fetch_all(db.pool())
    .await?;
    let items: Vec<(String, String)> = sqlx::query_as(&db.sql(
        "SELECT l.invoice_id, l.description FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id \
         WHERE i.patient_id = ? AND i.visit_date >= ? AND i.visit_date <= ? AND l.deleted_at IS NULL AND l.quantity > 0 ORDER BY l.id",
    ))
    .bind(pid)
    .bind(from)
    .bind(to)
    .fetch_all(db.pool())
    .await?;
    for (id, what) in items {
        if let Some(b) = bills.iter_mut().find(|b| b.id == id) {
            b.items.push(what);
        }
    }
    let (start, end) = (crate::day_ms(from), crate::day_ms(to) + 86_400_000);
    let mut money: Vec<StatementMoney> = vec![];
    for sql in [
        "SELECT paid_at AS at, receipt_no AS no, method_code AS method, amount FROM payments WHERE patient_id = ? AND status = 'completed' AND deleted_at IS NULL AND paid_at >= ? AND paid_at < ?",
        "SELECT refunded_at AS at, refund_no AS no, method_code AS method, -amount AS amount FROM refunds WHERE patient_id = ? AND deleted_at IS NULL AND refunded_at >= ? AND refunded_at < ?",
    ] {
        money.extend(sqlx::query_as::<_, StatementMoney>(&db.sql(sql)).bind(pid).bind(start).bind(end).fetch_all(db.pool()).await?);
    }
    money.sort_by_key(|m| m.at);
    let sum = |f: fn(&StatementBill) -> i64| bills.iter().map(f).sum();
    Ok(Statement {
        head: super::clinical::clinic_head(db, clinic_id).await?,
        from: from.into(),
        to: to.into(),
        name: shown_name(&d.full_name),
        mrn: d.mrn,
        billed: sum(|b| b.total),
        paid: sum(|b| b.paid),
        given_back: sum(|b| b.given_back),
        due: sum(|b| if b.account.is_none() { b.balance } else { 0 }),
        bills,
        money,
    })
}

// ---------------------------------------------------------------- edit, archive

/// Change the patient's details (the same fields as registration; the MRN never changes).
pub async fn update(db: &Db, id: &str, p: &NewPatient, user: Option<&str>) -> Result<Record> {
    let d = details(db, id).await?;
    if d.status == "merged" {
        return Err(StoreError::Conflict("This record was merged; change the record it was merged into".into()));
    }
    let (given, family) = (clean(&p.given_name), clean(&p.family_name));
    let (given, family) = if given.is_none() && family.is_none() { (Some(p.name.trim().to_owned()).filter(|s| !s.is_empty()), None) } else { (given, family) };
    let full = [given.as_deref(), family.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let name_status = if full.is_empty() { "unknown" } else { "known" };
    let (birth, estimated) = match (clean(&p.birth_date), p.age) {
        (Some(b), _) if age_on(&b, &today()).is_some() => (Some(b), d.birth_date.as_deref() == clean(&p.birth_date).as_deref() && d.birth_date_estimated == 1),
        (_, Some(a)) if (0..=130).contains(&a) => {
            let t = today();
            (Some(format!("{:04}{}", t[..4].parse::<i64>().unwrap_or(2000) - a, &t[4..])), true)
        }
        _ => (None, false),
    };
    let email = clean(&p.email);
    if email.as_deref().is_some_and(|e| !e.contains('@')) {
        return Err(StoreError::Invalid("Email is not valid".into()));
    }
    let raw_phone = clean(&p.phone);
    let phone = raw_phone.as_deref().map(normalize_phone).filter(|s| !s.is_empty());
    let language = p.preferred_language.clone().filter(|l| patients::LANGUAGES.contains(&l.as_str())).unwrap_or_else(|| d.preferred_language.clone());
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    let q = tx.sql(
        "UPDATE patients SET given_name = ?, family_name = ?, full_name = ?, name_status = ?, gender = ?, birth_date = ?, birth_date_estimated = ?, phone = ?, phone_e164 = ?, \
         email = ?, address = ?, preferred_language = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    );
    sqlx::query(&q)
        .bind(&given)
        .bind(&family)
        .bind(&full)
        .bind(name_status)
        .bind(p.gender.as_deref().and_then(patients::gender))
        .bind(&birth)
        .bind(super::flag(estimated))
        .bind(&raw_phone)
        .bind(&phone)
        .bind(&email)
        .bind(address_json(&p.line1, &p.city, &p.district, &p.postal_code))
        .bind(&language)
        .bind(hlc)
        .bind(dev)
        .bind(id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("patients", id, "update", &json!({"full_name": full, "phone_e164": phone})).await?;
    if let Some(f) = clean(&p.file_no) {
        let has: i64 = sqlx::query_scalar(
            &tx.sql("SELECT COUNT(*) FROM patient_identifiers WHERE patient_id = ? AND system = 'local_legacy' AND value = ? AND deleted_at IS NULL"),
        )
        .bind(id)
        .bind(&f)
        .fetch_one(&mut *tx.tx)
        .await?;
        if has == 0 {
            patients::add_identifier(&mut tx, id, "local_legacy", &f).await?;
        }
    }
    log_in(&mut tx, id, user, "change", Some("Details")).await?;
    tx.commit().await?;
    record(db, id).await
}

/// Archive (hidden from search, not counted in the plan) or reactivate.
pub async fn set_archived(db: &Db, id: &str, archived: bool, user: Option<&str>) -> Result<()> {
    let d = details(db, id).await?;
    if d.status == "merged" {
        return Err(StoreError::Conflict("This record was merged".into()));
    }
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    let status = if archived { "archived" } else { "active" };
    sqlx::query(&tx.sql("UPDATE patients SET status = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(status)
        .bind(hlc)
        .bind(dev)
        .bind(id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("patients", id, "update", &json!({"status": status})).await?;
    log_in(&mut tx, id, user, "change", Some(if archived { "Archived" } else { "Reactivated" })).await?;
    tx.commit().await
}

/// "Not the same": stop offering this pair as a possible duplicate.
pub async fn not_duplicate(db: &Db, id: &str, other: &str, user: Option<&str>) -> Result<()> {
    details(db, id).await?;
    details(db, other).await?;
    let mut tx = db.begin().await?;
    for (a, b) in [(id, other), (other, id)] {
        let iid = clinicflow_domain::new_id();
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql(
            "INSERT INTO patient_identifiers (id, patient_id, system, value, is_primary, version, updated_at, updated_by_device) VALUES (?, ?, 'not_duplicate_of', ?, 0, 1, ?, ?) \
             ON CONFLICT (system, value) DO NOTHING",
        ))
        .bind(&iid)
        .bind(a)
        .bind(format!("{b}:{a}"))
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("patient_identifiers", &iid, "insert", &json!({"patient_id": a, "system": "not_duplicate_of"})).await?;
    }
    log_in(&mut tx, id, user, "change", Some("Not the same as a possible duplicate")).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- other numbers and contacts

#[derive(Debug, Clone, Deserialize)]
pub struct NewContact {
    /// phone | email
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
    #[serde(default)]
    pub label: Option<String>,
}

pub async fn add_contact(db: &Db, pid: &str, c: &NewContact, user: Option<&str>) -> Result<Contact> {
    details(db, pid).await?;
    let value = c.value.trim().to_owned();
    let (kind, e164) = match c.kind.as_str() {
        "email" if value.contains('@') => ("email", None),
        "phone" => {
            let e = normalize_phone(&value);
            if e.len() < 9 {
                return Err(StoreError::Invalid("Phone number is not valid".into()));
            }
            ("phone", Some(e))
        }
        _ => return Err(StoreError::Invalid("Give a phone number or an email".into())),
    };
    let id = clinicflow_domain::new_id();
    let label = clean(&c.label);
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "INSERT INTO patient_contacts (id, patient_id, type, value, value_e164, label, is_primary, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 0, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(pid)
    .bind(kind)
    .bind(&value)
    .bind(&e164)
    .bind(&label)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patient_contacts", &id, "insert", &json!({"patient_id": pid, "type": kind})).await?;
    log_in(&mut tx, pid, user, "change", Some("Added a contact")).await?;
    tx.commit().await?;
    Ok(Contact { id, kind: kind.into(), value, label })
}

pub async fn remove_contact(db: &Db, pid: &str, contact_id: &str, user: Option<&str>) -> Result<()> {
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    let n = sqlx::query(&tx.sql("UPDATE patient_contacts SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND patient_id = ? AND deleted_at IS NULL"))
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .bind(contact_id)
        .bind(pid)
        .execute(&mut *tx.tx)
        .await?;
    if n.rows_affected() == 0 {
        return Err(StoreError::NotFound);
    }
    tx.log("patient_contacts", contact_id, "delete", &json!({"patient_id": pid})).await?;
    log_in(&mut tx, pid, user, "change", Some("Removed a contact")).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- family

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewRelation {
    /// A patient…
    #[serde(default)]
    pub related_patient_id: Option<String>,
    /// …or someone who is not one.
    #[serde(default)]
    pub related_name: Option<String>,
    #[serde(default)]
    pub related_phone: Option<String>,
    /// Who they are to the patient (MTH, SPS, CHILD…).
    pub relationship: String,
    #[serde(default)]
    pub is_emergency_contact: bool,
}

async fn insert_relation(tx: &mut Tx, pid: &str, r: &NewRelation, rel: &str, shares: bool, emergency: bool) -> Result<()> {
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(tx);
    let phone = clean(&r.related_phone);
    sqlx::query(&tx.sql(
        "INSERT INTO patient_relationships (id, patient_id, related_patient_id, related_name, related_phone, related_phone_e164, relationship, shares_phone, is_emergency_contact, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(pid)
    .bind(clean(&r.related_patient_id))
    .bind(clean(&r.related_name))
    .bind(&phone)
    .bind(phone.as_deref().map(normalize_phone))
    .bind(rel)
    .bind(super::flag(shares))
    .bind(super::flag(emergency))
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patient_relationships", &id, "insert", &json!({"patient_id": pid, "relationship": rel})).await
}

/// Link a family member. A link between two patients is kept from both sides (Ahmed: Spouse Amina; Amina: Spouse Ahmed).
pub async fn add_relation(db: &Db, pid: &str, r: &NewRelation, user: Option<&str>) -> Result<()> {
    let me = details(db, pid).await?;
    if !RELATIONSHIPS.iter().any(|(c, _)| *c == r.relationship) {
        return Err(StoreError::Invalid("Choose who they are to the patient".into()));
    }
    let mut tx = db.begin().await?;
    match clean(&r.related_patient_id) {
        Some(other) => {
            if other == pid {
                return Err(StoreError::Invalid("A patient can't be linked to themselves".into()));
            }
            let them = details(db, &other).await?;
            let linked: i64 = sqlx::query_scalar(
                &tx.sql("SELECT COUNT(*) FROM patient_relationships WHERE patient_id = ? AND related_patient_id = ? AND deleted_at IS NULL"),
            )
            .bind(pid)
            .bind(&other)
            .fetch_one(&mut *tx.tx)
            .await?;
            if linked > 0 {
                return Err(StoreError::Conflict(format!("{} is already linked", shown_name(&them.full_name))));
            }
            let shares = me.phone_e164.is_some() && me.phone_e164 == them.phone_e164;
            insert_relation(&mut tx, pid, r, &r.relationship, shares, r.is_emergency_contact).await?;
            let back = NewRelation { related_patient_id: Some(pid.to_owned()), relationship: inverse(&r.relationship).into(), ..Default::default() };
            insert_relation(&mut tx, &other, &back, inverse(&r.relationship), shares, false).await?;
        }
        None => {
            if clean(&r.related_name).is_none() {
                return Err(StoreError::Invalid("Fill in their name".into()));
            }
            let shares = me.phone_e164.is_some() && clean(&r.related_phone).map(|p| normalize_phone(&p)) == me.phone_e164;
            insert_relation(&mut tx, pid, r, &r.relationship, shares, r.is_emergency_contact).await?;
        }
    }
    log_in(&mut tx, pid, user, "change", Some("Linked a family member")).await?;
    tx.commit().await
}

/// Remove a family link (from both sides). Both patient records stay.
pub async fn remove_relation(db: &Db, pid: &str, rel_id: &str, user: Option<&str>) -> Result<()> {
    let other: Option<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT related_patient_id FROM patient_relationships WHERE id = ? AND patient_id = ? AND deleted_at IS NULL"))
            .bind(rel_id)
            .bind(pid)
            .fetch_optional(db.pool())
            .await?;
    let Some(other) = other else { return Err(StoreError::NotFound) };
    let mut tx = db.begin().await?;
    let ids: Vec<String> = match &other {
        Some(o) => sqlx::query_scalar(&tx.sql(
            "SELECT id FROM patient_relationships WHERE deleted_at IS NULL AND ((patient_id = ? AND related_patient_id = ?) OR (patient_id = ? AND related_patient_id = ?))",
        ))
        .bind(pid)
        .bind(o)
        .bind(o)
        .bind(pid)
        .fetch_all(&mut *tx.tx)
        .await?,
        None => vec![rel_id.to_owned()],
    };
    for id in ids {
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql("UPDATE patient_relationships SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
            .bind(now_ms())
            .bind(hlc)
            .bind(dev)
            .bind(&id)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("patient_relationships", &id, "delete", &json!({})).await?;
    }
    log_in(&mut tx, pid, user, "change", Some("Removed a family link")).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- documents

pub const CATEGORIES: [(&str, &str, bool); 12] = [
    ("lab_report", "Lab report", true),
    ("scan_report", "Scan report", true),
    ("scan_image", "Scan image", true),
    ("prescription", "Prescription", true),
    ("medical_certificate", "Medical certificate", true),
    ("discharge_summary", "Discharge summary", true),
    ("referral", "Referral", true),
    ("historical_record", "Old medical record", true),
    ("id_proof", "ID proof", false),
    ("insurance", "Insurance", false),
    ("consent", "Consent", false),
    ("other", "Other", false),
];

pub fn is_clinical(category: &str) -> bool {
    CATEGORIES.iter().any(|(c, _, clinical)| *c == category && *clinical)
}

/// A file already saved by the caller.
#[derive(Debug, Clone)]
pub struct StoredFile {
    pub id: String,
    /// `local` (on `node`) or a storage account's id.
    pub disk: String,
    pub node: String,
    pub path: String,
    pub original_name: String,
    pub mime: String,
    pub size: i64,
    pub checksum: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DocumentInfo {
    pub category: String,
    pub title: String,
    #[serde(default)]
    pub document_date: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, sqlx::FromRow)]
pub struct PatientDocument {
    pub id: String,
    pub document_id: String,
    pub category: String,
    pub title: String,
    pub document_date: Option<String>,
    pub created_at: i64,
    pub mime: String,
    pub size: i64,
    pub classification: String,
    pub node: String,
    #[serde(skip)]
    pub disk: String,
    pub uploaded_by_name: Option<String>,
    /// 1: the patient sees it on the portal.
    pub show_in_portal: i64,
}

pub fn check_document(info: &DocumentInfo) -> Result<()> {
    if !CATEGORIES.iter().any(|(c, ..)| *c == info.category) {
        return Err(StoreError::Invalid("Choose the type of document".into()));
    }
    if info.title.trim().is_empty() {
        return Err(StoreError::Invalid("Give the document a title".into()));
    }
    if let Some(d) = clean(&info.document_date)
        && age_on(&d, &today()).is_none()
    {
        return Err(StoreError::Invalid("Date on document: a date in the past".into()));
    }
    Ok(())
}

pub async fn add_document(db: &Db, pid: &str, info: &DocumentInfo, f: &StoredFile, clinic_id: Option<&str>, user: Option<&str>) -> Result<PatientDocument> {
    check_document(info)?;
    details(db, pid).await?;
    let classification = if is_clinical(&info.category) { "clinical" } else { "administrative" };
    let now = now_ms();
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "INSERT INTO documents (id, clinic_id, disk, node, path, original_name, mime, size, checksum, classification, uploaded_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&f.id)
    .bind(clinic_id)
    .bind(&f.disk)
    .bind(&f.node)
    .bind(&f.path)
    .bind(&f.original_name)
    .bind(&f.mime)
    .bind(f.size)
    .bind(&f.checksum)
    .bind(classification)
    .bind(user)
    .bind(now)
    .bind(hlc)
    .bind(&dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("documents", &f.id, "insert", &json!({"mime": f.mime, "size": f.size})).await?;
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "INSERT INTO patient_documents (id, patient_id, document_id, category, title, document_date, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(pid)
    .bind(&f.id)
    .bind(&info.category)
    .bind(info.title.trim())
    .bind(clean(&info.document_date))
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patient_documents", &id, "insert", &json!({"patient_id": pid, "category": info.category})).await?;
    log_in(&mut tx, pid, user, "document", Some(&format!("Uploaded {}", info.title.trim()))).await?;
    tx.commit().await?;
    documents(db, pid, true).await?.into_iter().find(|d| d.id == id).ok_or(StoreError::NotFound)
}

const DOC_SELECT: &str = "SELECT pd.id, pd.document_id, pd.category, pd.title, pd.document_date, pd.created_at, d.mime, d.size, d.classification, d.node, d.disk, u.name AS uploaded_by_name, pd.show_in_portal \
    FROM patient_documents pd JOIN documents d ON d.id = pd.document_id LEFT JOIN users u ON u.id = d.uploaded_by";

/// The patient's documents; clinical ones only for clinical staff.
pub async fn documents(db: &Db, pid: &str, clinical_staff: bool) -> Result<Vec<PatientDocument>> {
    let all: Vec<PatientDocument> = sqlx::query_as(
        &db.sql(&format!("{DOC_SELECT} WHERE pd.patient_id = ? AND pd.deleted_at IS NULL ORDER BY COALESCE(pd.document_date, '') DESC, pd.created_at DESC")),
    )
    .bind(pid)
    .fetch_all(db.pool())
    .await?;
    Ok(all.into_iter().filter(|d| clinical_staff || d.classification != "clinical").collect())
}

/// Where a document's file is (path on its node), after checking who may open it. Each opening is logged.
pub async fn open_document(db: &Db, pid: &str, doc_id: &str, clinical_staff: bool, user: Option<&str>) -> Result<(PatientDocument, String)> {
    let d: PatientDocument = sqlx::query_as(&db.sql(&format!("{DOC_SELECT} WHERE pd.id = ? AND pd.patient_id = ? AND pd.deleted_at IS NULL")))
        .bind(doc_id)
        .bind(pid)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    if d.classification == "clinical" && !clinical_staff {
        return Err(StoreError::Invalid("Clinical document — only clinical staff can open it".into()));
    }
    let path: String = sqlx::query_scalar(&db.sql("SELECT path FROM documents WHERE id = ?")).bind(&d.document_id).fetch_one(db.pool()).await?;
    log_access(db, pid, user, "document", Some(&format!("Opened {}", d.title))).await?;
    Ok((d, path))
}

/// "Show in portal": let the patient see this document, or stop it.
pub async fn show_in_portal(db: &Db, pid: &str, doc_id: &str, clinical_staff: bool, on: bool, user: Option<&str>) -> Result<()> {
    let d = documents(db, pid, clinical_staff).await?.into_iter().find(|d| d.id == doc_id).ok_or(StoreError::NotFound)?;
    if (d.show_in_portal == 1) == on {
        return Ok(());
    }
    let mut tx = db.begin().await?;
    super::lab::update(&mut tx, "patient_documents", doc_id, &[("show_in_portal", super::lab::V::N(Some(i64::from(on))))]).await?;
    let what = format!("{} {} on the portal", if on { "Showed" } else { "Hid" }, d.title);
    log_in(&mut tx, pid, user, "document", Some(&what)).await?;
    tx.commit().await
}

/// What staff chose to show this patient on the portal.
pub async fn portal_documents(db: &Db, pid: &str) -> Result<Vec<PatientDocument>> {
    Ok(documents(db, pid, true).await?.into_iter().filter(|d| d.show_in_portal == 1).collect())
}

/// The patient opens one of them. Returns it with its file's path.
pub async fn open_portal_document(db: &Db, pid: &str, doc_id: &str) -> Result<(PatientDocument, String)> {
    let d = portal_documents(db, pid).await?.into_iter().find(|d| d.id == doc_id).ok_or(StoreError::NotFound)?;
    let path: String = sqlx::query_scalar(&db.sql("SELECT path FROM documents WHERE id = ?")).bind(&d.document_id).fetch_one(db.pool()).await?;
    log_access(db, pid, None, "portal", Some(&format!("{} opened by the patient on the portal", d.title))).await?;
    Ok((d, path))
}

// ---------------------------------------------------------------- merge

/// Tables whose rows move to the record that is kept.
const MOVES: [&str; 36] = [
    "pay_first_waivers",
    "patient_identifiers",
    "patient_contacts",
    "patient_documents",
    "patient_access_log",
    "encounters",
    "queue_tokens",
    "prescriptions",
    "invoices",
    "payments",
    "pharmacy_orders",
    "medication_dispenses",
    "sales",
    "whatsapp_conversations",
    "appointments",
    "appointment_waitlist",
    "booking_requests",
    "observations",
    "clinical_notes",
    "conditions",
    "allergies",
    "procedures",
    "follow_ups",
    "lab_orders",
    "lab_reports",
    "scan_orders",
    "refunds",
    "patient_messages",
    "visit_feedback",
    "abdm_care_contexts",
    "abdm_consents",
    "certificates",
    "referrals",
    "patient_consents",
    "record_access_grants",
    "tasks",
];

/// Tables the merge brings together in their own way: one row per clinic, and both ends of a family link.
#[cfg(test)]
const MERGED_SPECIALLY: [&str; 2] = ["patient_clinics", "patient_relationships"];

/// Details that can differ between the two records, with the words staff see.
const FIELDS: [(&str, &str); 8] = [
    ("given_name", "First name"),
    ("family_name", "Last name"),
    ("gender", "Gender"),
    ("birth_date", "Date of birth"),
    ("phone_e164", "Phone"),
    ("email", "Email"),
    ("address", "Address"),
    ("preferred_language", "Language"),
];

#[derive(Debug, Clone, Serialize)]
pub struct Difference {
    pub field: &'static str,
    pub label: &'static str,
    pub keep: Option<String>,
    pub duplicate: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergePreview {
    pub keep: Patient,
    pub duplicate: Patient,
    /// Both have a value and they differ: staff choose.
    pub differences: Vec<Difference>,
    /// Only the duplicate has it: filled in by itself.
    pub filled: Vec<&'static str>,
    /// What moves, by table ("encounters": 2…), plus clinics and family links.
    pub affected: BTreeMap<String, i64>,
}

fn field(d: &Details, f: &str) -> Option<String> {
    match f {
        "given_name" => d.given_name.clone(),
        "family_name" => d.family_name.clone(),
        "gender" => d.gender.clone(),
        "birth_date" => d.birth_date.clone(),
        "phone_e164" => d.phone_e164.clone(),
        "email" => d.email.clone(),
        "address" => d.address.clone(),
        "preferred_language" => Some(d.preferred_language.clone()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

async fn usable(db: &Db, id: &str) -> Result<Details> {
    let d = details(db, id).await?;
    if d.status == "merged" {
        return Err(StoreError::Conflict(format!("{} is already merged", d.mrn)));
    }
    Ok(d)
}

pub async fn merge_preview(db: &Db, keep: &str, duplicate: &str) -> Result<MergePreview> {
    if keep == duplicate {
        return Err(StoreError::Invalid("Pick a different record".into()));
    }
    let (k, d) = (usable(db, keep).await?, usable(db, duplicate).await?);
    let mut differences = Vec::new();
    let mut filled = Vec::new();
    for (f, label) in FIELDS {
        match (field(&k, f), field(&d, f)) {
            (Some(a), Some(b)) if a != b => differences.push(Difference { field: f, label, keep: Some(a), duplicate: Some(b) }),
            (None, Some(_)) => filled.push(label),
            _ => {}
        }
    }
    let mut affected = BTreeMap::new();
    for t in MOVES.iter().chain(["patient_clinics"].iter()) {
        let n: i64 = sqlx::query_scalar(&db.sql(&format!("SELECT COUNT(*) FROM {t} WHERE patient_id = ? AND deleted_at IS NULL")))
            .bind(duplicate)
            .fetch_one(db.pool())
            .await?;
        if n > 0 {
            affected.insert((*t).to_owned(), n);
        }
    }
    let links: i64 = sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM patient_relationships WHERE patient_id = ? AND deleted_at IS NULL"))
        .bind(duplicate)
        .fetch_one(db.pool())
        .await?;
    if links > 0 {
        affected.insert("patient_relationships".into(), links);
    }
    Ok(MergePreview { keep: patients::get(db, keep).await?, duplicate: patients::get(db, duplicate).await?, differences, filled, affected })
}

#[derive(Debug, Clone, Deserialize)]
pub struct MergeRequest {
    pub keep_id: String,
    pub duplicate_id: String,
    /// For each differing field: "keep" (default) or "duplicate".
    #[serde(default)]
    pub choose: BTreeMap<String, String>,
    pub reason: String,
}

/// Merge the duplicate into the record kept: everything moves, the duplicate stays as "merged" and its MRN keeps
/// working. One transaction; recorded in patient_merges and both records' "Who opened".
pub async fn merge(db: &Db, m: &MergeRequest, user: Option<&str>) -> Result<Record> {
    let reason = m.reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Give a reason for the merge".into()));
    }
    let preview = merge_preview(db, &m.keep_id, &m.duplicate_id).await?;
    let (k, d) = (details(db, &m.keep_id).await?, details(db, &m.duplicate_id).await?);
    let (keep, dup) = (m.keep_id.as_str(), m.duplicate_id.as_str());
    let mut tx = db.begin().await?;

    // The kept record's details: its own, the duplicate's where chosen, and the duplicate's where it had none.
    let mut resolution = serde_json::Map::new();
    let mut vals: BTreeMap<&str, Option<String>> = BTreeMap::new();
    for (f, _) in FIELDS {
        let from_dup = match (field(&k, f), field(&d, f)) {
            (None, Some(_)) => true,
            (Some(a), Some(b)) if a != b => m.choose.get(f).is_some_and(|c| c == "duplicate"),
            _ => false,
        };
        if from_dup {
            resolution.insert(f.to_owned(), json!("duplicate"));
        }
        vals.insert(f, if from_dup { field(&d, f) } else { field(&k, f) });
    }
    let given = vals["given_name"].clone();
    let family = vals["family_name"].clone();
    let full = [given.as_deref(), family.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let estimated = if resolution.contains_key("birth_date") { d.birth_date_estimated } else { k.birth_date_estimated };
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "UPDATE patients SET given_name = ?, family_name = ?, full_name = ?, name_status = ?, gender = ?, birth_date = ?, birth_date_estimated = ?, phone_e164 = ?, phone = COALESCE(?, phone), \
         email = ?, address = ?, preferred_language = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    ))
    .bind(&given)
    .bind(&family)
    .bind(&full)
    .bind(if full.is_empty() { "unknown" } else { "known" })
    .bind(&vals["gender"])
    .bind(&vals["birth_date"])
    .bind(estimated)
    .bind(&vals["phone_e164"])
    .bind(&vals["phone_e164"])
    .bind(&vals["email"])
    .bind(&vals["address"])
    .bind(vals["preferred_language"].clone().unwrap_or_else(|| "en".into()))
    .bind(hlc)
    .bind(&dev)
    .bind(keep)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patients", keep, "update", &json!({"merged_from": d.mrn})).await?;

    // Rows that simply move.
    for t in MOVES {
        let (hlc, dev) = stamp(&tx);
        let extra = if t == "patient_identifiers" { ", is_primary = 0" } else { "" };
        sqlx::query(&tx.sql(&format!(
            "UPDATE {t} SET patient_id = ?{extra}, version = version + 1, updated_at = ?, updated_by_device = ? WHERE patient_id = ? AND deleted_at IS NULL"
        )))
        .bind(keep)
        .bind(hlc)
        .bind(dev)
        .bind(dup)
        .execute(&mut *tx.tx)
        .await?;
    }

    // Clinics: one row per clinic, earliest first visit and latest last visit.
    #[derive(sqlx::FromRow)]
    struct Pc {
        id: String,
        clinic_id: String,
        first_visit_at: Option<i64>,
        last_visit_at: Option<i64>,
        local_file_no: Option<String>,
    }
    let dup_pcs: Vec<Pc> = sqlx::query_as(
        &tx.sql("SELECT id, clinic_id, first_visit_at, last_visit_at, local_file_no FROM patient_clinics WHERE patient_id = ? AND deleted_at IS NULL"),
    )
    .bind(dup)
    .fetch_all(&mut *tx.tx)
    .await?;
    for pc in dup_pcs {
        let mine: Option<Pc> = sqlx::query_as(
            &tx.sql("SELECT id, clinic_id, first_visit_at, last_visit_at, local_file_no FROM patient_clinics WHERE patient_id = ? AND clinic_id = ?"),
        )
        .bind(keep)
        .bind(&pc.clinic_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let (hlc, dev) = stamp(&tx);
        match mine {
            Some(m) => {
                let first = [m.first_visit_at, pc.first_visit_at].into_iter().flatten().min();
                let last = [m.last_visit_at, pc.last_visit_at].into_iter().flatten().max();
                sqlx::query(&tx.sql(
                    "UPDATE patient_clinics SET first_visit_at = ?, last_visit_at = ?, local_file_no = COALESCE(local_file_no, ?), deleted_at = NULL, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
                ))
                .bind(first)
                .bind(last)
                .bind(&pc.local_file_no)
                .bind(hlc)
                .bind(&dev)
                .bind(&m.id)
                .execute(&mut *tx.tx)
                .await?;
                let (hlc, dev) = stamp(&tx);
                sqlx::query(&tx.sql("UPDATE patient_clinics SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
                    .bind(now_ms())
                    .bind(hlc)
                    .bind(dev)
                    .bind(&pc.id)
                    .execute(&mut *tx.tx)
                    .await?;
            }
            None => {
                sqlx::query(&tx.sql("UPDATE patient_clinics SET patient_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
                    .bind(keep)
                    .bind(hlc)
                    .bind(dev)
                    .bind(&pc.id)
                    .execute(&mut *tx.tx)
                    .await?;
            }
        }
    }

    // Family links: both sides point to the record kept; links between the two records go.
    for (col, other_col) in [("patient_id", "related_patient_id"), ("related_patient_id", "patient_id")] {
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql(&format!(
            "UPDATE patient_relationships SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE {col} = ? AND {other_col} = ? AND deleted_at IS NULL"
        )))
        .bind(now_ms())
        .bind(hlc)
        .bind(&dev)
        .bind(dup)
        .bind(keep)
        .execute(&mut *tx.tx)
        .await?;
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql(&format!(
            "UPDATE patient_relationships SET {col} = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE {col} = ? AND deleted_at IS NULL"
        )))
        .bind(keep)
        .bind(hlc)
        .bind(dev)
        .bind(dup)
        .execute(&mut *tx.tx)
        .await?;
    }

    // The duplicate stays, marked merged; its MRN (now one of the kept record's numbers) keeps finding the patient.
    let (hlc, dev) = stamp(&tx);
    sqlx::query(
        &tx.sql("UPDATE patients SET status = 'merged', merged_into_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"),
    )
    .bind(keep)
    .bind(hlc)
    .bind(dev)
    .bind(dup)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patients", dup, "update", &json!({"status": "merged", "merged_into_id": keep})).await?;

    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "INSERT INTO patient_merges (id, source_id, target_id, performed_by, reason, conflict_resolution, affected_counts, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(dup)
    .bind(keep)
    .bind(user)
    .bind(reason)
    .bind(Value::Object(resolution).to_string())
    .bind(json!(preview.affected).to_string())
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patient_merges", &id, "insert", &json!({"source_id": dup, "target_id": keep})).await?;
    log_in(&mut tx, keep, user, "merge", Some(&format!("{} merged into this record: {reason}", d.mrn))).await?;
    log_in(&mut tx, dup, user, "merge", Some(&format!("Merged into {}", k.mrn))).await?;
    tx.commit().await?;
    record(db, keep).await
}

/// Find a patient by any of their numbers, a merged MRN included (it opens the record it was merged into).
pub async fn by_number(db: &Db, number: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(&db.sql("SELECT patient_id FROM patient_identifiers WHERE value = ? AND deleted_at IS NULL"))
        .bind(number.trim())
        .fetch_optional(db.pool())
        .await?)
}

#[cfg(test)]
mod merge_tests {
    use super::{MERGED_SPECIALLY, MOVES};

    /// A new table about patients must move with them: forgetting one would leave records on a removed patient.
    #[test]
    fn every_patient_table_is_merged() {
        let mut seen = 0;
        for (_, sql) in crate::migrate::TENANT {
            for part in sql.split("CREATE TABLE IF NOT EXISTS ").skip(1) {
                let (name, body) = part.split_once(" (").unwrap();
                let body = body.split_once("\n);").map(|b| b.0).unwrap_or(body);
                if body.lines().any(|l| l.trim_start().starts_with("patient_id ")) {
                    seen += 1;
                    assert!(MOVES.contains(&name) || MERGED_SPECIALLY.contains(&name), "{name} has a patient but is not merged");
                }
            }
        }
        assert_eq!(seen, MOVES.len() + MERGED_SPECIALLY.len());
    }
}
