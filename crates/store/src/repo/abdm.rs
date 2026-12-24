//! ABDM (Ayushman Bharat Digital Mission), port step 9f: the company's connection, patients' ABHA, visits offered to
//! an ABHA ("care contexts"), the consents patients gave, and what was exchanged. The talking is in `clinicflow-abdm`.

use super::lab::{V, insert, update};
use super::patients::add_identifier;
use crate::{Db, Result, StoreError, Tx, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const NUMBER: &str = "abha_number";
pub const ADDRESS: &str = "abha_address";

/// Visits finished within this many days are offered.
const DAYS: i64 = 30;
/// Give up on a visit after this many tries, an hour apart ("Link now" starts again).
const TRIES: i64 = 5;

// ---------------------------------------------------------------- connection

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Connection {
    pub environment: String,
    pub client_id: String,
    #[serde(skip)]
    pub secret_sealed: String,
    pub hip_id: Option<String>,
    #[serde(skip)]
    pub facilities: String,
    pub status: String,
    pub last_error: Option<String>,
    pub verified_at: Option<i64>,
}

impl Connection {
    /// Clinic id to its own facility id.
    pub fn by_clinic(&self) -> BTreeMap<String, String> {
        serde_json::from_str(&self.facilities).unwrap_or_default()
    }
    /// The facility id a clinic's visits are shared under.
    pub fn facility(&self, clinic_id: &str) -> Option<String> {
        self.by_clinic().remove(clinic_id).or_else(|| self.hip_id.clone())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectionIn {
    pub environment: String,
    pub client_id: String,
    /// Empty keeps the saved one.
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub hip_id: String,
    #[serde(default)]
    pub facilities: BTreeMap<String, String>,
}

pub async fn connection(db: &Db) -> Result<Option<Connection>> {
    Ok(sqlx::query_as(
        "SELECT environment, client_id, secret_sealed, hip_id, facilities, status, last_error, verified_at FROM abdm_connection WHERE id = 'abdm'",
    )
    .fetch_optional(db.pool())
    .await?)
}

/// Tidy and check what was typed. Returns it with every facility id once.
pub fn check(mut c: ConnectionIn) -> Result<(ConnectionIn, Vec<String>)> {
    let bad = |m: &str| Err(StoreError::Invalid(m.into()));
    if !matches!(c.environment.as_str(), "sandbox" | "production") {
        return bad("Choose sandbox or production");
    }
    c.client_id = c.client_id.trim().into();
    c.client_secret = c.client_secret.trim().into();
    c.hip_id = c.hip_id.trim().into();
    c.facilities = c.facilities.into_iter().map(|(k, v)| (k, v.trim().to_owned())).filter(|(_, v)| !v.is_empty()).collect();
    if c.client_id.is_empty() {
        return bad("Enter the client id ABDM gave you");
    }
    let mut ids: Vec<String> = c.facilities.values().cloned().chain((!c.hip_id.is_empty()).then(|| c.hip_id.clone())).collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return bad("Enter a health facility id, for the company or for each clinic");
    }
    if ids.iter().chain([&c.client_id]).any(|v| v.len() > 120 || !v.chars().all(|ch| ch.is_ascii_graphic())) || c.client_secret.len() > 500 {
        return bad("Ids have no spaces and at most 120 characters");
    }
    Ok((c, ids))
}

pub async fn save_connection(db: &Db, c: &ConnectionIn, secret_sealed: &str, status: &str) -> Result<()> {
    let q = db.sql(
        "INSERT INTO abdm_connection (id, environment, client_id, secret_sealed, hip_id, facilities, status, changed_at) VALUES ('abdm', ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (id) DO UPDATE SET environment = excluded.environment, client_id = excluded.client_id, secret_sealed = excluded.secret_sealed, \
         hip_id = excluded.hip_id, facilities = excluded.facilities, status = excluded.status, changed_at = excluded.changed_at",
    );
    sqlx::query(&q)
        .bind(&c.environment)
        .bind(&c.client_id)
        .bind(secret_sealed)
        .bind((!c.hip_id.is_empty()).then_some(&c.hip_id))
        .bind(json!(c.facilities).to_string())
        .bind(status)
        .bind(now_ms())
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn clinics(db: &Db) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as("SELECT id, name FROM clinics WHERE deleted_at IS NULL AND status = 'active' ORDER BY name").fetch_all(db.pool()).await?)
}

pub async fn checked(db: &Db, error: Option<&str>) -> Result<()> {
    let q = db.sql("UPDATE abdm_connection SET status = ?, last_error = ?, verified_at = ? WHERE id = 'abdm'");
    let (status, at) = if error.is_none() { ("verified", Some(now_ms())) } else { ("failed", None) };
    sqlx::query(&q).bind(status).bind(error.map(short)).bind(at).execute(db.pool()).await?;
    Ok(())
}

fn short(s: &str) -> String {
    s.chars().take(500).collect()
}

// ---------------------------------------------------------------- activity (no health data)

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Exchange {
    pub id: String,
    pub direction: String,
    pub operation: String,
    pub ok: i64,
    pub detail: Option<String>,
    pub created_at: i64,
}

pub async fn log(db: &Db, direction: &str, operation: &str, request_id: Option<&str>, result: std::result::Result<&str, &str>) -> Result<()> {
    let (ok, detail) = match result {
        Ok(d) => (1_i64, d),
        Err(e) => (0, e),
    };
    sqlx::query(&db.sql("INSERT INTO abdm_log (id, direction, operation, request_id, ok, detail, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)"))
        .bind(clinicflow_domain::new_id())
        .bind(direction)
        .bind(operation)
        .bind(request_id)
        .bind(ok)
        .bind((!detail.is_empty()).then(|| short(detail)))
        .bind(now_ms())
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn activity(db: &Db) -> Result<Vec<Exchange>> {
    Ok(sqlx::query_as("SELECT id, direction, operation, ok, detail, created_at FROM abdm_log ORDER BY created_at DESC, id DESC LIMIT 100")
        .fetch_all(db.pool())
        .await?)
}

// ---------------------------------------------------------------- a patient's ABHA

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Abha {
    pub number: Option<String>,
    pub address: Option<String>,
}

pub async fn abha(db: &Db, patient_id: &str) -> Result<Abha> {
    let q = db.sql("SELECT system, value FROM patient_identifiers WHERE patient_id = ? AND system IN ('abha_number', 'abha_address') AND deleted_at IS NULL ORDER BY updated_at");
    let rows: Vec<(String, String)> = sqlx::query_as(&q).bind(patient_id).fetch_all(db.pool()).await?;
    let mut a = Abha::default();
    for (system, value) in rows {
        if system == NUMBER { a.number = Some(value) } else { a.address = Some(value) }
    }
    Ok(a)
}

/// Keep the patient's ABHA in place of an earlier one. One that another patient has is refused.
pub async fn set_abha(tx: &mut Tx, patient_id: &str, a: &Abha) -> Result<()> {
    forget(tx, patient_id).await?;
    for (system, value) in [(ADDRESS, &a.address), (NUMBER, &a.number)] {
        let Some(value) = value.as_deref().filter(|v| !v.is_empty()) else { continue };
        let q = tx.sql("SELECT id, patient_id, deleted_at FROM patient_identifiers WHERE system = ? AND value = ?");
        let had: Option<(String, String, Option<i64>)> = sqlx::query_as(&q).bind(system).bind(value).fetch_optional(&mut *tx.tx).await?;
        match had {
            None => add_identifier(tx, patient_id, system, value).await?,
            Some((id, _, Some(_))) => update(tx, "patient_identifiers", &id, &[("patient_id", V::T(Some(patient_id))), ("deleted_at", V::N(None))]).await?,
            Some(_) => {
                return Err(StoreError::Conflict("This ABHA is already on another patient's record. If they are the same person, merge the records.".into()));
            }
        }
    }
    // Visits already offered to an earlier ABHA are offered again to this one.
    if let Some(address) = &a.address {
        let q = tx.sql("SELECT id FROM abdm_care_contexts WHERE patient_id = ? AND (abha_address <> ? OR status = 'removed')");
        let ids: Vec<String> = sqlx::query_scalar(&q).bind(patient_id).bind(address).fetch_all(&mut *tx.tx).await?;
        for id in ids {
            let v = [("abha_address", V::T(Some(address))), ("status", V::T(Some("pending"))), ("attempts", V::N(Some(0))), ("tried_at", V::N(None))];
            update(tx, "abdm_care_contexts", &id, &v).await?;
        }
    }
    Ok(())
}

async fn forget(tx: &mut Tx, patient_id: &str) -> Result<()> {
    let q = tx.sql("SELECT id FROM patient_identifiers WHERE patient_id = ? AND system IN ('abha_number', 'abha_address') AND deleted_at IS NULL");
    let ids: Vec<String> = sqlx::query_scalar(&q).bind(patient_id).fetch_all(&mut *tx.tx).await?;
    for id in ids {
        update(tx, "patient_identifiers", &id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    }
    Ok(())
}

/// Take the ABHA off the record: nothing more is offered or shared.
pub async fn remove_abha(tx: &mut Tx, patient_id: &str) -> Result<()> {
    forget(tx, patient_id).await?;
    let q = tx.sql("SELECT id FROM abdm_care_contexts WHERE patient_id = ? AND status <> 'removed'");
    let ids: Vec<String> = sqlx::query_scalar(&q).bind(patient_id).fetch_all(&mut *tx.tx).await?;
    for id in ids {
        update(tx, "abdm_care_contexts", &id, &[("status", V::T(Some("removed")))]).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Person {
    pub id: String,
    pub mrn: String,
    pub full_name: Option<String>,
    pub gender: Option<String>,
    pub birth_date: Option<String>,
    pub birth_date_estimated: i64,
}

pub async fn person(db: &Db, patient_id: &str) -> Result<Person> {
    let q =
        db.sql("SELECT id, mrn, full_name, gender, birth_date, birth_date_estimated FROM patients WHERE id = ? AND deleted_at IS NULL AND status <> 'merged'");
    sqlx::query_as(&q).bind(patient_id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

/// Patients with an ABHA address (or just one of them).
pub async fn people(db: &Db, only: Option<&str>) -> Result<Vec<String>> {
    // An empty text stands for "all" (an untyped NULL is refused by Postgres).
    let q = db.sql(
        "SELECT DISTINCT i.patient_id FROM patient_identifiers i JOIN patients p ON p.id = i.patient_id \
         WHERE i.system = 'abha_address' AND i.deleted_at IS NULL AND p.deleted_at IS NULL AND (? = '' OR i.patient_id = ?)",
    );
    let one = only.unwrap_or("");
    Ok(sqlx::query_scalar(&q).bind(one).bind(one).fetch_all(db.pool()).await?)
}

// ---------------------------------------------------------------- visits offered to an ABHA

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Visit {
    pub id: String,
    pub clinic_id: String,
    pub encounter_id: String,
    pub reference: String,
    pub display: String,
    pub abha_address: String,
    pub status: String,
    pub last_error: Option<String>,
    pub linked_at: Option<i64>,
    pub patient_id: String,
    pub patient: Option<String>,
    pub mrn: String,
    pub visit_date: String,
}

const VISIT: &str = "SELECT c.id, c.clinic_id, c.encounter_id, c.reference, c.display, c.abha_address, c.status, c.last_error, c.linked_at, c.patient_id, \
    p.full_name AS patient, p.mrn, e.visit_date FROM abdm_care_contexts c JOIN patients p ON p.id = c.patient_id JOIN encounters e ON e.id = c.encounter_id \
    WHERE c.deleted_at IS NULL";

/// Offer the patient's finished visits that have a signed note. Returns how many were new.
pub async fn offer(db: &Db, patient_id: &str, address: &str) -> Result<usize> {
    #[derive(sqlx::FromRow)]
    struct New {
        id: String,
        encounter_no: String,
        clinic_id: String,
        visit_date: String,
        clinic: String,
        doctor: Option<String>,
    }
    let since = crate::day_of(now_ms() - DAYS * 86_400_000);
    let q = db.sql(
        "SELECT e.id, e.encounter_no, e.clinic_id, e.visit_date, c.name AS clinic, d.name AS doctor FROM encounters e JOIN clinics c ON c.id = e.clinic_id \
         LEFT JOIN practitioners d ON d.id = e.practitioner_id WHERE e.patient_id = ? AND e.status = 'finished' AND e.visit_date >= ? AND e.deleted_at IS NULL \
         AND EXISTS (SELECT 1 FROM clinical_notes n WHERE n.encounter_id = e.id AND n.status = 'final' AND n.deleted_at IS NULL) \
         AND NOT EXISTS (SELECT 1 FROM abdm_care_contexts a WHERE a.encounter_id = e.id)",
    );
    let new: Vec<New> = sqlx::query_as(&q).bind(patient_id).bind(since).fetch_all(db.pool()).await?;
    if new.is_empty() {
        return Ok(0);
    }
    let mut tx = db.begin().await?;
    for v in &new {
        let display = format!("Consultation on {}{}, {}", v.visit_date, v.doctor.as_ref().map(|d| format!(" with {d}")).unwrap_or_default(), v.clinic);
        let cols = [
            ("clinic_id", V::T(Some(&v.clinic_id))),
            ("patient_id", V::T(Some(patient_id))),
            ("encounter_id", V::T(Some(&v.id))),
            ("reference", V::T(Some(&v.encounter_no))),
            ("display", V::T(Some(&display))),
            ("abha_address", V::T(Some(address))),
            ("status", V::T(Some("pending"))),
            ("attempts", V::N(Some(0))),
            ("created_at", V::N(Some(now_ms()))),
        ];
        insert(&mut tx, "abdm_care_contexts", &clinicflow_domain::new_id(), &cols).await?;
    }
    tx.commit().await?;
    Ok(new.len())
}

/// Visits of a patient still to be linked. `again` also takes those given up on or tried within the hour.
pub async fn waiting(db: &Db, patient_id: &str, again: bool) -> Result<Vec<Visit>> {
    let q = db.sql(&format!(
        "{VISIT} AND c.patient_id = ? AND c.status IN ('pending', 'failed') AND c.attempts < ? AND (c.tried_at IS NULL OR c.tried_at < ?) ORDER BY e.visit_date"
    ));
    let (tries, before) = if again { (i64::MAX, i64::MAX) } else { (TRIES, now_ms() - 3_600_000) };
    Ok(sqlx::query_as(&q).bind(patient_id).bind(tries).bind(before).fetch_all(db.pool()).await?)
}

/// Record what happened to these visits. `Ok(true)` ABDM confirmed them; `Ok(false)` the answer comes later.
pub async fn tried(db: &Db, visits: &[Visit], request_id: Option<&str>, result: std::result::Result<bool, &str>) -> Result<()> {
    let mut tx = db.begin().await?;
    let error = result.err().map(short);
    let status = match result {
        Ok(true) => "linked",
        Ok(false) => "sent",
        Err(_) => "failed",
    };
    for v in visits {
        let q = tx.sql("UPDATE abdm_care_contexts SET attempts = attempts + 1 WHERE id = ?");
        sqlx::query(&q).bind(&v.id).execute(&mut *tx.tx).await?;
        let cols = [
            ("status", V::T(Some(status))),
            ("request_id", V::T(request_id)),
            ("last_error", V::T(error.as_deref())),
            ("tried_at", V::N(Some(now_ms()))),
            ("linked_at", V::N((status == "linked").then(now_ms))),
        ];
        update(&mut tx, "abdm_care_contexts", &v.id, &cols).await?;
    }
    tx.commit().await
}

/// ABDM's answer to a link request. Returns the ABHA address it was about.
pub async fn answered(db: &Db, request_id: &str, error: Option<&str>) -> Result<Option<String>> {
    let q = db.sql("SELECT id, abha_address FROM abdm_care_contexts WHERE request_id = ? AND status = 'sent'");
    let rows: Vec<(String, String)> = sqlx::query_as(&q).bind(request_id).fetch_all(db.pool()).await?;
    let mut tx = db.begin().await?;
    for (id, _) in &rows {
        let e = error.map(short);
        let cols = [
            ("status", V::T(Some(if e.is_some() { "failed" } else { "linked" }))),
            ("last_error", V::T(e.as_deref())),
            ("linked_at", V::N(e.is_none().then(now_ms))),
        ];
        update(&mut tx, "abdm_care_contexts", id, &cols).await?;
    }
    tx.commit().await?;
    Ok(rows.into_iter().next().map(|r| r.1))
}

pub async fn visits(db: &Db, patient_id: Option<&str>) -> Result<Vec<Visit>> {
    let who = if patient_id.is_some() { "AND c.patient_id = ?" } else { "" };
    let q = db.sql(&format!("{VISIT} {who} AND c.status <> 'removed' ORDER BY e.visit_date DESC, c.id DESC LIMIT 100"));
    let mut q = sqlx::query_as(&q);
    if let Some(p) = patient_id {
        q = q.bind(p);
    }
    Ok(q.fetch_all(db.pool()).await?)
}

/// A visit that may be shared: offered to this ABHA, which is still on the patient's record.
pub async fn shareable(db: &Db, reference: &str, address: &str) -> Result<Option<Visit>> {
    let q = db.sql(&format!(
        "{VISIT} AND c.reference = ? AND c.abha_address = ? AND c.status IN ('sent', 'linked') AND EXISTS (SELECT 1 FROM patient_identifiers i \
         WHERE i.patient_id = c.patient_id AND i.system = 'abha_address' AND i.value = c.abha_address AND i.deleted_at IS NULL)"
    ));
    Ok(sqlx::query_as(&q).bind(reference).bind(address).fetch_optional(db.pool()).await?)
}

// ---------------------------------------------------------------- link tokens

pub enum Token {
    Ready(String),
    /// Asked for a moment ago; ABDM answers on the callback address.
    Coming,
    Missing,
}

pub async fn token(db: &Db, address: &str, hip_id: &str) -> Result<Token> {
    let q = db.sql("SELECT token_sealed, requested_at FROM abdm_link_tokens WHERE abha_address = ? AND hip_id = ?");
    let row: Option<(Option<String>, i64)> = sqlx::query_as(&q).bind(address).bind(hip_id).fetch_optional(db.pool()).await?;
    Ok(match row {
        Some((Some(t), _)) => Token::Ready(t),
        Some((None, at)) if at > now_ms() - 30 * 60_000 => Token::Coming,
        _ => Token::Missing,
    })
}

pub async fn token_asked(db: &Db, address: &str, hip_id: &str, request_id: &str, token_sealed: Option<&str>) -> Result<()> {
    let q = db.sql(
        "INSERT INTO abdm_link_tokens (id, abha_address, hip_id, request_id, requested_at, token_sealed, received_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (abha_address, hip_id) DO UPDATE SET request_id = excluded.request_id, requested_at = excluded.requested_at, \
         token_sealed = excluded.token_sealed, received_at = excluded.received_at",
    );
    let now = now_ms();
    let got = token_sealed.map(|_| now);
    sqlx::query(&q)
        .bind(clinicflow_domain::new_id())
        .bind(address)
        .bind(hip_id)
        .bind(request_id)
        .bind(now)
        .bind(token_sealed)
        .bind(got)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// The token came for a request we made: which ABHA address it was for.
pub async fn token_came(db: &Db, request_id: &str, token_sealed: &str) -> Result<Option<String>> {
    let q = db.sql("UPDATE abdm_link_tokens SET token_sealed = ?, received_at = ? WHERE request_id = ? RETURNING abha_address");
    Ok(sqlx::query_scalar(&q).bind(token_sealed).bind(now_ms()).bind(request_id).fetch_optional(db.pool()).await?)
}

pub async fn token_drop(db: &Db, address: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM abdm_link_tokens WHERE abha_address = ?")).bind(address).execute(db.pool()).await?;
    Ok(())
}

/// The patient with this ABHA address.
pub async fn patient_of(db: &Db, address: &str) -> Result<Option<String>> {
    let q = db.sql("SELECT patient_id FROM patient_identifiers WHERE system = 'abha_address' AND value = ? AND deleted_at IS NULL");
    Ok(sqlx::query_scalar(&q).bind(address).fetch_optional(db.pool()).await?)
}

// ---------------------------------------------------------------- consents

#[derive(Debug, Clone, Default, Serialize, sqlx::FromRow)]
pub struct Consent {
    pub id: String,
    pub consent_id: String,
    pub patient_id: Option<String>,
    pub patient: Option<String>,
    pub abha_address: Option<String>,
    pub purpose: Option<String>,
    pub requester: Option<String>,
    #[serde(skip)]
    pub hi_types: String,
    #[serde(skip)]
    pub care_contexts: String,
    pub status: String,
    pub date_from: Option<i64>,
    pub date_to: Option<i64>,
    pub erase_at: Option<i64>,
    pub created_at: i64,
}

impl Consent {
    pub fn covers(&self) -> Vec<String> {
        serde_json::from_str(&self.care_contexts).unwrap_or_default()
    }
    pub fn types(&self) -> Vec<String> {
        serde_json::from_str(&self.hi_types).unwrap_or_default()
    }
    /// Why nothing may be sent for it now.
    pub fn refused(&self, now: i64) -> Option<&'static str> {
        if self.status != "GRANTED" {
            Some("The consent is not active")
        } else if self.erase_at.is_some_and(|t| t <= now) {
            Some("The consent has expired")
        } else if !self.types().iter().any(|t| t == "OPConsultation") {
            Some("The consent does not cover consultations")
        } else {
            None
        }
    }
}

const CONSENT: &str = "SELECT c.id, c.consent_id, c.patient_id, p.full_name AS patient, c.abha_address, c.purpose, c.requester, c.hi_types, c.care_contexts, c.status, \
    c.date_from, c.date_to, c.erase_at, c.created_at FROM abdm_consents c LEFT JOIN patients p ON p.id = c.patient_id WHERE c.deleted_at IS NULL";

pub async fn consent(db: &Db, consent_id: &str) -> Result<Option<Consent>> {
    Ok(sqlx::query_as(&db.sql(&format!("{CONSENT} AND c.consent_id = ?"))).bind(consent_id).fetch_optional(db.pool()).await?)
}

pub async fn consents(db: &Db) -> Result<Vec<Consent>> {
    Ok(sqlx::query_as(&format!("{CONSENT} ORDER BY c.created_at DESC, c.id DESC LIMIT 100")).fetch_all(db.pool()).await?)
}

/// Keep a granted consent, or mark one as ended. One that ended never comes back.
pub async fn keep_consent(db: &Db, c: &Consent) -> Result<()> {
    let old = consent(db, &c.consent_id).await?;
    let mut tx = db.begin().await?;
    match old {
        Some(o) if o.status == "GRANTED" && c.status != "GRANTED" => {
            update(&mut tx, "abdm_consents", &o.id, &[("status", V::T(Some(&c.status)))]).await?;
        }
        Some(_) => return Ok(()),
        None => {
            let cols = [
                ("consent_id", V::T(Some(&c.consent_id))),
                ("patient_id", V::T(c.patient_id.as_deref())),
                ("abha_address", V::T(c.abha_address.as_deref())),
                ("purpose", V::T(c.purpose.as_deref())),
                ("requester", V::T(c.requester.as_deref())),
                ("hi_types", V::T(Some(if c.hi_types.is_empty() { "[]" } else { &c.hi_types }))),
                ("care_contexts", V::T(Some(if c.care_contexts.is_empty() { "[]" } else { &c.care_contexts }))),
                ("status", V::T(Some(&c.status))),
                ("date_from", V::N(c.date_from)),
                ("date_to", V::N(c.date_to)),
                ("erase_at", V::N(c.erase_at)),
                ("created_at", V::N(Some(now_ms()))),
            ];
            insert(&mut tx, "abdm_consents", &clinicflow_domain::new_id(), &cols).await?;
        }
    }
    tx.commit().await
}

// ---------------------------------------------------------------- summary and incoming calls

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub linked: i64,
    pub waiting: i64,
    pub failed: i64,
    pub consents: i64,
    pub patients: i64,
}

pub async fn summary(db: &Db) -> Result<Summary> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT status, CAST(COUNT(*) AS BIGINT) FROM abdm_care_contexts WHERE deleted_at IS NULL GROUP BY status").fetch_all(db.pool()).await?;
    let mut s = Summary::default();
    for (status, n) in rows {
        match status.as_str() {
            "linked" => s.linked = n,
            "failed" => s.failed = n,
            "pending" | "sent" => s.waiting += n,
            _ => {}
        }
    }
    let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM abdm_consents WHERE status = 'GRANTED' AND deleted_at IS NULL AND (erase_at IS NULL OR erase_at > ?)");
    s.consents = sqlx::query_scalar(&q).bind(now_ms()).fetch_one(db.pool()).await?;
    s.patients = people(db, None).await?.len() as i64;
    Ok(s)
}

#[derive(Debug, sqlx::FromRow)]
pub struct Call {
    pub id: String,
    pub external_id: String,
    pub kind: String,
    pub payload: String,
    pub attempts: i64,
}

/// Keep a call from ABDM, once per request id.
pub async fn received(db: &Db, request_id: &str, kind: &str, payload: &Value) -> Result<bool> {
    let q = db.sql(
        "INSERT INTO webhook_inbox (id, provider, external_id, kind, payload, status, attempts, received_at) VALUES (?, 'abdm', ?, ?, ?, 'pending', 0, ?) \
         ON CONFLICT (provider, external_id) DO NOTHING",
    );
    let r = sqlx::query(&q).bind(clinicflow_domain::new_id()).bind(request_id).bind(kind).bind(payload.to_string()).bind(now_ms()).execute(db.pool()).await?;
    Ok(r.rows_affected() == 1)
}

/// Take the next calls to work on, oldest first.
pub async fn calls(db: &Db) -> Result<Vec<Call>> {
    let rows: Vec<Call> = sqlx::query_as(
        "SELECT id, external_id, kind, payload, attempts FROM webhook_inbox WHERE provider = 'abdm' AND status IN ('pending', 'retry') ORDER BY received_at, id LIMIT 20",
    )
    .fetch_all(db.pool())
    .await?;
    let mut out = vec![];
    for r in rows {
        let q = db.sql("UPDATE webhook_inbox SET status = 'processing', attempts = attempts + 1 WHERE id = ? AND status IN ('pending', 'retry')");
        if sqlx::query(&q).bind(&r.id).execute(db.pool()).await?.rows_affected() == 1 {
            out.push(r);
        }
    }
    Ok(out)
}

/// Finish a call. The payload goes once it was dealt with: it names people.
pub async fn handled(db: &Db, call: &Call, error: Option<&str>) -> Result<()> {
    let status = match error {
        None => "done",
        Some(_) if call.attempts + 1 >= 5 => "failed",
        Some(_) => "retry",
    };
    let q = db.sql("UPDATE webhook_inbox SET status = ?, last_error = ?, processed_at = ?, payload = ? WHERE id = ?");
    let payload = if status == "done" { "{}" } else { &call.payload };
    sqlx::query(&q).bind(status).bind(error.map(short)).bind(now_ms()).bind(payload).bind(&call.id).execute(db.pool()).await?;
    Ok(())
}
