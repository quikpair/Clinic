//! Nurse vitals and the doctor's consultation (mock-up docs/mockups/vitals-consultation.html, port step 5).
//! Tables: `observations` (vital signs), `clinical_notes` (draft → final → superseded by an amendment),
//! `conditions` (diagnoses and long-term problems), `allergies`, `follow_ups`, `patients.no_known_allergies`.
//! Complete = final note + encounters::finish (charges to billing, medicines to the pharmacy) + follow-up, in one Tx.

use super::encounters::{self, ChargeIn, EncounterRow, Finish, MedicineIn};
use super::lab::{V, insert};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::booking::add_days;
use clinicflow_domain::dose::{self, Taken};
use clinicflow_domain::encounter::EncounterStatus;
use clinicflow_domain::families::{self, Risk};
use clinicflow_domain::vitals::{self, Vital};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- small helpers

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

async fn soft_delete(tx: &mut Tx, table: &str, id: &str) -> Result<()> {
    let (hlc, dev) = (tx.hlc(), tx.device());
    let n =
        sqlx::query(&tx.sql(&format!(
            "UPDATE {table} SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND deleted_at IS NULL"
        )))
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .bind(id)
        .execute(&mut *tx.tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(StoreError::NotFound);
    }
    tx.log(table, id, "delete", &json!({})).await
}

// ---------------------------------------------------------------- vitals

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Obs {
    pub id: String,
    pub encounter_id: Option<String>,
    pub code: String,
    pub value_tenths: Option<i64>,
    pub unit: Option<String>,
    pub interpretation: Option<String>,
    pub effective_at: i64,
    #[sqlx(skip)]
    pub label: String,
    /// "98.6"
    #[sqlx(skip)]
    pub value: String,
}

fn finish_obs(mut o: Obs) -> Obs {
    if let Some(v) = Vital::parse(&o.code) {
        o.label = v.spec().label.into();
    }
    o.value = o.value_tenths.map(vitals::show_tenths).unwrap_or_default();
    o
}

const OBS: &str = "SELECT id, encounter_id, code, value_tenths, unit, interpretation, effective_at FROM observations";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VitalsIn {
    /// Vital code → the number as typed ("98.6"). Empty ones are skipped.
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    /// The patient's main complaint, for the doctor's note.
    #[serde(default)]
    pub complaint: Option<String>,
}

/// The nurse saves vitals: refused if a number is impossible; BMI from weight and height; the visit becomes
/// "Vitals done" (triaged) when it was waiting.
pub async fn record_vitals(db: &Db, encounter_id: &str, v: &VitalsIn, user: Option<&str>) -> Result<Vec<Obs>> {
    let mut values: Vec<(Vital, i64)> = Vec::new();
    for (code, text) in &v.values {
        if text.trim().is_empty() {
            continue;
        }
        let vital = Vital::parse(code).ok_or_else(|| StoreError::Invalid(format!("Unknown vital {code}")))?;
        let t = vitals::parse_tenths(text).ok_or_else(|| StoreError::Invalid(format!("{}: type a number like 98.6", vital.spec().label)))?;
        vitals::check(vital, t).map_err(|e| StoreError::Invalid(e.to_string()))?;
        values.push((vital, t));
    }
    let get = |x: Vital| values.iter().find(|(v, _)| *v == x).map(|(_, t)| *t);
    if let (Some(s), Some(d)) = (get(Vital::BpSystolic), get(Vital::BpDiastolic))
        && d >= s
    {
        return Err(StoreError::Invalid("BP: the top number must be bigger than the bottom one".into()));
    }
    if get(Vital::BpSystolic).is_some() != get(Vital::BpDiastolic).is_some() {
        return Err(StoreError::Invalid("BP needs both numbers, e.g. 120 / 80".into()));
    }
    if get(Vital::Bmi).is_none()
        && let (Some(w), Some(h)) = (get(Vital::WeightKg), get(Vital::HeightCm))
        && let Some(b) = vitals::bmi(w, h)
        && vitals::check(Vital::Bmi, b).is_ok()
    {
        values.push((Vital::Bmi, b));
    }
    let complaint = clean(&v.complaint);
    if values.is_empty() && complaint.is_none() {
        return Err(StoreError::Invalid("Type at least one vital".into()));
    }
    let mut tx = db.begin().await?;
    let e = encounters::row(&mut tx, encounter_id).await?;
    if matches!(e.status.as_str(), "finished" | "cancelled") {
        return Err(StoreError::Conflict("This visit is already over".into()));
    }
    let now = now_ms();
    for (vital, t) in &values {
        let s = vital.spec();
        let id = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql(
            "INSERT INTO observations (id, clinic_id, patient_id, encounter_id, category, code, loinc, value_tenths, unit, interpretation, status, effective_at, performer_user_id, created_at, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, 'vital-signs', ?, ?, ?, ?, ?, 'final', ?, ?, ?, 1, ?, ?)",
        ))
        .bind(&id)
        .bind(&e.clinic_id)
        .bind(&e.patient_id)
        .bind(encounter_id)
        .bind(s.code)
        .bind(s.loinc)
        .bind(*t)
        .bind(s.unit)
        .bind(vitals::interpret(*vital, *t))
        .bind(now)
        .bind(user)
        .bind(now)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("observations", &id, "insert", &json!({"encounter_id": encounter_id, "code": s.code})).await?;
    }
    if let Some(c) = complaint {
        let mut note = draft_in(&mut tx, &e, user).await?;
        if note.chief_complaint.as_deref().is_none_or(str::is_empty) {
            note.chief_complaint = Some(c);
            write_note(&mut tx, &note).await?;
        }
    }
    if e.status == "arrived" {
        encounters::set_status(&mut tx, encounter_id, EncounterStatus::Triaged, user).await?;
    }
    tx.commit().await?;
    vitals_of(db, encounter_id).await
}

/// The latest of each vital taken at this visit.
pub async fn vitals_of(db: &Db, encounter_id: &str) -> Result<Vec<Obs>> {
    let all: Vec<Obs> = sqlx::query_as(&db.sql(&format!("{OBS} WHERE encounter_id = ? AND deleted_at IS NULL ORDER BY effective_at DESC")))
        .bind(encounter_id)
        .fetch_all(db.pool())
        .await?;
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Obs> = all.into_iter().filter(|o| seen.insert(o.code.clone())).map(finish_obs).collect();
    let order = |c: &str| Vital::ALL.iter().position(|v| v.spec().code == c).unwrap_or(99);
    out.sort_by_key(|o| order(&o.code));
    Ok(out)
}

/// Today's waiting patients for the nurse, those without vitals first.
#[derive(Debug, Clone, Serialize)]
pub struct VitalsRow {
    #[serde(flatten)]
    pub encounter: EncounterRow,
    pub vitals: Vec<Obs>,
}

pub async fn vitals_worklist(db: &Db) -> Result<Vec<VitalsRow>> {
    let mut out = Vec::new();
    for e in encounters::today_list(db, None).await? {
        if !matches!(e.status.as_str(), "arrived" | "triaged" | "planned") {
            continue;
        }
        let vitals = vitals_of(db, &e.id).await?;
        out.push(VitalsRow { encounter: e, vitals });
    }
    out.sort_by_key(|r| (!r.vitals.is_empty(), r.encounter.created_at));
    Ok(out)
}

// ---------------------------------------------------------------- notes

#[derive(Debug, Clone, Serialize, sqlx::FromRow, Default)]
pub struct Note {
    pub id: String,
    pub clinic_id: String,
    pub patient_id: String,
    pub encounter_id: String,
    pub practitioner_id: Option<String>,
    pub chief_complaint: Option<String>,
    pub history: Option<String>,
    pub examination: Option<String>,
    pub assessment: Option<String>,
    pub plan: Option<String>,
    pub advice: Option<String>,
    pub status: String,
    pub note_version: i64,
    pub supersedes_id: Option<String>,
    pub amendment_reason: Option<String>,
    pub finalized_at: Option<i64>,
    pub updated_at: i64,
    /// The extra form as filled: its name, and each question with the answer (JSON).
    pub form: Option<String>,
}

const NOTE: &str = "SELECT id, clinic_id, patient_id, encounter_id, practitioner_id, chief_complaint, history, examination, assessment, plan, advice, \
    status, note_version, supersedes_id, amendment_reason, finalized_at, updated_at, form FROM clinical_notes";

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NoteIn {
    #[serde(default)]
    pub chief_complaint: Option<String>,
    #[serde(default)]
    pub history: Option<String>,
    #[serde(default)]
    pub examination: Option<String>,
    #[serde(default)]
    pub assessment: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub advice: Option<String>,
    /// The extra form for this speciality, if one is used. An amendment without it keeps the old answers.
    #[serde(default)]
    pub form: Option<super::doctor_tools::Filled>,
}

impl NoteIn {
    fn apply(&self, n: &mut Note) {
        n.chief_complaint = clean(&self.chief_complaint);
        n.history = clean(&self.history);
        n.examination = clean(&self.examination);
        n.assessment = clean(&self.assessment);
        n.plan = clean(&self.plan);
        n.advice = clean(&self.advice);
    }
}

async fn form_of(tx: &mut Tx, n: &NoteIn) -> Result<Option<String>> {
    match &n.form {
        Some(f) => super::doctor_tools::fill(tx, f).await,
        None => Ok(None),
    }
}

/// The visit's current note: the draft, or the latest final one.
async fn current_tx(tx: &mut Tx, encounter_id: &str) -> Result<Option<Note>> {
    let q = tx.sql(&format!("{NOTE} WHERE encounter_id = ? AND status <> 'superseded' AND deleted_at IS NULL ORDER BY note_version DESC LIMIT 1"));
    Ok(sqlx::query_as(&q).bind(encounter_id).fetch_optional(&mut *tx.tx).await?)
}

pub async fn current_note(db: &Db, encounter_id: &str) -> Result<Option<Note>> {
    Ok(sqlx::query_as(&db.sql(&format!("{NOTE} WHERE encounter_id = ? AND status <> 'superseded' AND deleted_at IS NULL ORDER BY note_version DESC LIMIT 1")))
        .bind(encounter_id)
        .fetch_optional(db.pool())
        .await?)
}

/// The draft for this visit, made when there is none. A visit with a final note has no draft: Amend instead.
async fn draft_in(tx: &mut Tx, e: &EncounterRow, user: Option<&str>) -> Result<Note> {
    if let Some(n) = current_tx(tx, &e.id).await? {
        if n.status == "final" {
            return Err(StoreError::Conflict("This visit's note is final. Use Amend to change it.".into()));
        }
        return Ok(n);
    }
    let id = clinicflow_domain::new_id();
    let now = now_ms();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO clinical_notes (id, clinic_id, patient_id, encounter_id, practitioner_id, author_user_id, status, note_version, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, 'draft', 1, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(&e.clinic_id)
    .bind(&e.patient_id)
    .bind(&e.id)
    .bind(&e.practitioner_id)
    .bind(user)
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("clinical_notes", &id, "insert", &json!({"encounter_id": e.id, "status": "draft"})).await?;
    let q = tx.sql(&format!("{NOTE} WHERE id = ?"));
    Ok(sqlx::query_as(&q).bind(&id).fetch_one(&mut *tx.tx).await?)
}

async fn write_note(tx: &mut Tx, n: &Note) -> Result<()> {
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "UPDATE clinical_notes SET chief_complaint = ?, history = ?, examination = ?, assessment = ?, plan = ?, advice = ?, form = ?, \
         version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND status = 'draft'",
    ))
    .bind(&n.chief_complaint)
    .bind(&n.history)
    .bind(&n.examination)
    .bind(&n.assessment)
    .bind(&n.plan)
    .bind(&n.advice)
    .bind(&n.form)
    .bind(hlc)
    .bind(dev)
    .bind(&n.id)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("clinical_notes", &n.id, "update", &json!({"draft": true})).await
}

/// Save the draft (the screen does this by itself every few seconds).
pub async fn save_draft(db: &Db, encounter_id: &str, input: &NoteIn, user: Option<&str>) -> Result<Note> {
    let mut tx = db.begin().await?;
    let e = encounters::row(&mut tx, encounter_id).await?;
    if e.status == "cancelled" {
        return Err(StoreError::Conflict("This visit was cancelled".into()));
    }
    let mut n = draft_in(&mut tx, &e, user).await?;
    input.apply(&mut n);
    n.form = form_of(&mut tx, input).await?;
    write_note(&mut tx, &n).await?;
    tx.commit().await?;
    current_note(db, encounter_id).await?.ok_or(StoreError::NotFound)
}

/// Change a final note: a new final version with the reason; the old one stays, marked superseded.
pub async fn amend(db: &Db, note_id: &str, input: &NoteIn, reason: &str, user: Option<&str>) -> Result<Note> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Why is the note being changed?".into()));
    }
    let mut tx = db.begin().await?;
    let q = tx.sql(&format!("{NOTE} WHERE id = ? AND deleted_at IS NULL"));
    let old: Note = sqlx::query_as(&q).bind(note_id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    if old.status != "final" {
        return Err(StoreError::Conflict("Only a final note is amended; a draft is simply edited".into()));
    }
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql("UPDATE clinical_notes SET status = 'superseded', version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(hlc)
        .bind(dev)
        .bind(note_id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("clinical_notes", note_id, "update", &json!({"status": "superseded"})).await?;
    let mut n = old.clone();
    input.apply(&mut n);
    if input.form.is_some() {
        n.form = form_of(&mut tx, input).await?;
    }
    let id = clinicflow_domain::new_id();
    let now = now_ms();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO clinical_notes (id, clinic_id, patient_id, encounter_id, practitioner_id, author_user_id, chief_complaint, history, examination, assessment, plan, advice, form, \
         status, note_version, supersedes_id, amendment_reason, finalized_by, finalized_at, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'final', ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(&old.clinic_id)
    .bind(&old.patient_id)
    .bind(&old.encounter_id)
    .bind(&old.practitioner_id)
    .bind(user)
    .bind(&n.chief_complaint)
    .bind(&n.history)
    .bind(&n.examination)
    .bind(&n.assessment)
    .bind(&n.plan)
    .bind(&n.advice)
    .bind(&n.form)
    .bind(old.note_version + 1)
    .bind(note_id)
    .bind(reason)
    .bind(user)
    .bind(now)
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("clinical_notes", &id, "insert", &json!({"encounter_id": old.encounter_id, "status": "final", "amends": note_id})).await?;
    tx.commit().await?;
    current_note(db, &old.encounter_id).await?.ok_or(StoreError::NotFound)
}

/// Earlier versions of a visit's note (amended ones), newest first.
pub async fn note_versions(db: &Db, encounter_id: &str) -> Result<Vec<Note>> {
    Ok(sqlx::query_as(&db.sql(&format!("{NOTE} WHERE encounter_id = ? AND deleted_at IS NULL ORDER BY note_version DESC")))
        .bind(encounter_id)
        .fetch_all(db.pool())
        .await?)
}

// ---------------------------------------------------------------- diagnoses and problems

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Condition {
    pub id: String,
    pub patient_id: String,
    pub encounter_id: Option<String>,
    pub code: Option<String>,
    pub text: String,
    /// encounter-diagnosis | problem-list-item
    pub category: String,
    pub clinical_status: String,
    pub is_primary: i64,
    pub created_at: i64,
}

const COND: &str = "SELECT id, patient_id, encounter_id, code, text, category, clinical_status, is_primary, created_at FROM conditions";

#[derive(Debug, Clone, Deserialize)]
pub struct ConditionIn {
    pub text: String,
    /// ICD-10 code when known.
    #[serde(default)]
    pub code: Option<String>,
    /// Also keep it on the patient's long-term problems (diabetes, hypertension).
    #[serde(default)]
    pub long_term: bool,
}

async fn insert_condition(
    tx: &mut Tx,
    patient_id: &str,
    encounter_id: Option<&str>,
    c: &ConditionIn,
    category: &str,
    primary: bool,
    user: Option<&str>,
) -> Result<String> {
    let id = clinicflow_domain::new_id();
    let code = clean(&c.code).map(|c| c.to_uppercase());
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO conditions (id, patient_id, encounter_id, code, code_system, text, category, clinical_status, is_primary, recorder_user_id, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'active', ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(patient_id)
    .bind(encounter_id)
    .bind(&code)
    .bind(code.as_ref().map(|_| "ICD-10"))
    .bind(c.text.trim())
    .bind(category)
    .bind(primary as i64)
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("conditions", &id, "insert", &json!({"patient_id": patient_id, "category": category})).await?;
    Ok(id)
}

/// A diagnosis for this visit (the first is the main one); "long-term" also adds it to the patient's problems.
pub async fn add_diagnosis(db: &Db, encounter_id: &str, c: &ConditionIn, user: Option<&str>) -> Result<Condition> {
    if c.text.trim().is_empty() {
        return Err(StoreError::Invalid("Type the diagnosis".into()));
    }
    let mut tx = db.begin().await?;
    let e = encounters::row(&mut tx, encounter_id).await?;
    let has: i64 = sqlx::query_scalar(
        &tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM conditions WHERE encounter_id = ? AND category = 'encounter-diagnosis' AND deleted_at IS NULL"),
    )
    .bind(encounter_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    let id = insert_condition(&mut tx, &e.patient_id, Some(encounter_id), c, "encounter-diagnosis", has == 0, user).await?;
    if c.long_term {
        let q = tx.sql(
            "SELECT CAST(COUNT(*) AS BIGINT) FROM conditions WHERE patient_id = ? AND category = 'problem-list-item' AND LOWER(text) = LOWER(?) AND deleted_at IS NULL",
        );
        let dup: i64 = sqlx::query_scalar(&q).bind(&e.patient_id).bind(c.text.trim()).fetch_one(&mut *tx.tx).await?;
        if dup == 0 {
            insert_condition(&mut tx, &e.patient_id, Some(encounter_id), c, "problem-list-item", false, user).await?;
        }
    }
    let q = tx.sql(&format!("{COND} WHERE id = ?"));
    let row: Condition = sqlx::query_as(&q).bind(&id).fetch_one(&mut *tx.tx).await?;
    tx.commit().await?;
    Ok(row)
}

/// Remove a diagnosis or problem (kept in history as deleted).
pub async fn remove_condition(db: &Db, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    soft_delete(&mut tx, "conditions", id).await?;
    tx.commit().await
}

pub async fn diagnoses_of(db: &Db, encounter_id: &str) -> Result<Vec<Condition>> {
    Ok(sqlx::query_as(
        &db.sql(&format!("{COND} WHERE encounter_id = ? AND category = 'encounter-diagnosis' AND deleted_at IS NULL ORDER BY is_primary DESC, created_at")),
    )
    .bind(encounter_id)
    .fetch_all(db.pool())
    .await?)
}

pub async fn problems_of(db: &Db, patient_id: &str) -> Result<Vec<Condition>> {
    Ok(sqlx::query_as(&db.sql(&format!(
        "{COND} WHERE patient_id = ? AND category = 'problem-list-item' AND clinical_status = 'active' AND deleted_at IS NULL ORDER BY created_at"
    )))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?)
}

// ---------------------------------------------------------------- procedures

/// Something done to the patient: a dressing, a suture, an injection into a joint.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Procedure {
    pub id: String,
    pub patient_id: String,
    pub encounter_id: Option<String>,
    pub code: Option<String>,
    pub text: String,
    pub note: Option<String>,
    pub performed_at: i64,
    pub performer: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProcedureIn {
    pub text: String,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn procedures_of(db: &Db, patient_id: &str) -> Result<Vec<Procedure>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT p.id, p.patient_id, p.encounter_id, p.code, p.text, p.note, p.performed_at, u.name AS performer FROM procedures p \
         LEFT JOIN users u ON u.id = p.performer_user_id WHERE p.patient_id = ? AND p.deleted_at IS NULL ORDER BY p.performed_at DESC, p.id DESC LIMIT 50",
    ))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?)
}

/// A procedure done in this visit, by the person signed in.
pub async fn add_procedure(db: &Db, encounter_id: &str, p: &ProcedureIn, user: Option<&str>) -> Result<String> {
    let text = p.text.trim();
    if text.is_empty() {
        return Err(StoreError::Invalid("Type what was done".into()));
    }
    let mut tx = db.begin().await?;
    let e = encounters::row(&mut tx, encounter_id).await?;
    let (id, now, code, note) = (clinicflow_domain::new_id(), now_ms(), clean(&p.code), clean(&p.note));
    let cols = [
        ("patient_id", V::T(Some(&e.patient_id))),
        ("encounter_id", V::T(Some(encounter_id))),
        ("code", V::T(code.as_deref())),
        ("text", V::T(Some(text))),
        ("status", V::T(Some("completed"))),
        ("note", V::T(note.as_deref())),
        ("performed_at", V::N(Some(now))),
        ("performer_user_id", V::T(user)),
        ("created_at", V::N(Some(now))),
    ];
    insert(&mut tx, "procedures", &id, &cols).await?;
    tx.commit().await?;
    Ok(id)
}

/// Taken off when written by mistake (kept in history as deleted).
pub async fn remove_procedure(db: &Db, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    soft_delete(&mut tx, "procedures", id).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- allergies

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Allergy {
    pub id: String,
    pub patient_id: String,
    pub allergen: String,
    pub category: String,
    pub reaction: Option<String>,
    pub criticality: String,
    pub created_at: i64,
}

const ALLERGY: &str = "SELECT id, patient_id, allergen, category, reaction, criticality, created_at FROM allergies";

#[derive(Debug, Clone, Deserialize)]
pub struct AllergyIn {
    pub allergen: String,
    /// medication | food | environment | other
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub reaction: Option<String>,
    /// low | high
    #[serde(default)]
    pub severe: bool,
}

pub async fn allergies_of(db: &Db, patient_id: &str) -> Result<Vec<Allergy>> {
    Ok(sqlx::query_as(&db.sql(&format!("{ALLERGY} WHERE patient_id = ? AND clinical_status = 'active' AND deleted_at IS NULL ORDER BY created_at")))
        .bind(patient_id)
        .fetch_all(db.pool())
        .await?)
}

pub async fn add_allergy(db: &Db, patient_id: &str, encounter_id: Option<&str>, a: &AllergyIn, user: Option<&str>) -> Result<Allergy> {
    let allergen = a.allergen.trim();
    if allergen.is_empty() {
        return Err(StoreError::Invalid("What is the patient allergic to?".into()));
    }
    let category = a.category.as_deref().filter(|c| matches!(*c, "medication" | "food" | "environment" | "other")).unwrap_or("medication");
    if allergies_of(db, patient_id).await?.iter().any(|x| x.allergen.eq_ignore_ascii_case(allergen)) {
        return Err(StoreError::Conflict(format!("{allergen} is already recorded")));
    }
    let id = clinicflow_domain::new_id();
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO allergies (id, patient_id, encounter_id, allergen, category, reaction, criticality, clinical_status, recorder_user_id, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'active', ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(patient_id)
    .bind(encounter_id)
    .bind(allergen)
    .bind(category)
    .bind(clean(&a.reaction))
    .bind(if a.severe { "high" } else { "low" })
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("allergies", &id, "insert", &json!({"patient_id": patient_id})).await?;
    // A recorded allergy replaces "No known allergies".
    set_nka_tx(&mut tx, patient_id, false).await?;
    tx.commit().await?;
    allergies_of(db, patient_id).await?.into_iter().find(|x| x.id == id).ok_or(StoreError::NotFound)
}

pub async fn remove_allergy(db: &Db, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    soft_delete(&mut tx, "allergies", id).await?;
    tx.commit().await
}

async fn set_nka_tx(tx: &mut Tx, patient_id: &str, on: bool) -> Result<()> {
    let (hlc, dev) = (tx.hlc(), tx.device());
    let n = sqlx::query(&tx.sql(
        "UPDATE patients SET no_known_allergies = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND no_known_allergies <> ?",
    ))
    .bind(on as i64)
    .bind(hlc)
    .bind(dev)
    .bind(patient_id)
    .bind(on as i64)
    .execute(&mut *tx.tx)
    .await?
    .rows_affected();
    if n > 0 {
        tx.log("patients", patient_id, "update", &json!({"no_known_allergies": on})).await?;
    }
    Ok(())
}

/// Tick "No known allergies". Refused while allergies are recorded.
pub async fn set_no_known_allergies(db: &Db, patient_id: &str, on: bool) -> Result<()> {
    if on && !allergies_of(db, patient_id).await?.is_empty() {
        return Err(StoreError::Conflict("Allergies are recorded for this patient".into()));
    }
    let mut tx = db.begin().await?;
    set_nka_tx(&mut tx, patient_id, on).await?;
    tx.commit().await
}

/// Medicines that look like a recorded allergy: "Allergy: Penicillin" for "Amoxicillin + penicillin…".
/// `generics` is what each medicine contains, where the clinic's list knows it, so a brand name is caught too.
pub fn allergy_warnings(allergies: &[Allergy], medicines: &[MedicineIn], generics: &[Option<String>]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, m) in medicines.iter().enumerate() {
        let contains = generics.get(i).cloned().flatten().unwrap_or_default().to_lowercase();
        let med = format!("{} {contains}", m.medicine_name.to_lowercase());
        for a in allergies.iter().filter(|a| a.category == "medication") {
            let al = a.allergen.to_lowercase();
            let first = med.split_whitespace().next().unwrap_or("");
            let risk = families::risk(&al, &med);
            if med.contains(&al) || risk == Some(Risk::Same) || (first.len() >= 4 && al.contains(first)) {
                out.push(format!("{} — allergy: {}", m.medicine_name.trim(), a.allergen));
            } else if risk == Some(Risk::Cross) {
                out.push(format!("{} — may also react, allergy: {}", m.medicine_name.trim(), a.allergen));
            }
        }
    }
    out
}

/// What the clinic's list knows of each medicine: by the one picked, else by the same name.
async fn known(db: &Db, medicines: &[MedicineIn]) -> Result<Vec<Taken>> {
    let q = db.sql(
        "SELECT generic_name, strength, form FROM medicines WHERE (id = ? OR LOWER(name) = ?) AND deleted_at IS NULL \
         ORDER BY CASE WHEN id = ? THEN 0 WHEN generic_name IS NOT NULL THEN 1 ELSE 2 END LIMIT 1",
    );
    let mut out = Vec::new();
    for m in medicines {
        let (id, name) = (m.medicine_id.as_deref().unwrap_or_default(), m.medicine_name.trim().to_lowercase());
        let row: Option<(Option<String>, Option<String>, String)> = sqlx::query_as(&q).bind(id).bind(name).bind(id).fetch_optional(db.pool()).await?;
        let (generic, strength, form) = row.map(|(g, s, f)| (g, s, Some(f))).unwrap_or_default();
        out.push(Taken { name: m.medicine_name.trim().to_owned(), generic, strength, form, per_day: m.morning + m.noon + m.night });
    }
    Ok(out)
}

// ---------------------------------------------------------------- the consultation

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct RxLine {
    pub medicine_id: Option<String>,
    pub medicine_name: String,
    pub frequency: Option<String>,
    pub duration_days: Option<i64>,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PastVisit {
    pub encounter_id: String,
    pub visit_date: String,
    pub doctor_name: Option<String>,
    pub diagnoses: Vec<String>,
    pub complaint: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct FollowUp {
    pub id: String,
    pub due_date: String,
    pub reason: Option<String>,
    pub status: String,
}

/// The top of a printed prescription.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Letterhead {
    pub clinic: String,
    pub address: String,
    pub phone: Option<String>,
    pub doctor: Option<String>,
    pub qualification: Option<String>,
    pub speciality: Option<String>,
    pub registration: Option<String>,
}

#[derive(sqlx::FromRow)]
struct HeadRow {
    name: String,
    address: Option<String>,
    phone: Option<String>,
    doctor: Option<String>,
    qualification: Option<String>,
    speciality: Option<String>,
    registration_no: Option<String>,
    registration_council: Option<String>,
}

/// An address on one line. Kept as JSON; an older plain-text address is used as it is.
pub(super) fn address_line(raw: Option<String>) -> String {
    let raw = raw.unwrap_or_default();
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(a)) => {
            let parts = ["line1", "city", "state", "postal_code"].iter().filter_map(|k| a.get(*k)?.as_str()).filter(|s| !s.trim().is_empty());
            parts.collect::<Vec<_>>().join(", ")
        }
        _ => raw,
    }
}

/// Paper from the clinic, not from one doctor.
pub(crate) async fn clinic_head(db: &Db, clinic_id: &str) -> Result<Letterhead> {
    let (clinic, address, phone): (String, Option<String>, Option<String>) =
        sqlx::query_as(&db.sql("SELECT name, address, COALESCE(phone, phone_e164) FROM clinics WHERE id = ?"))
            .bind(clinic_id)
            .fetch_optional(db.pool())
            .await?
            .ok_or(StoreError::NotFound)?;
    Ok(Letterhead { clinic, address: address_line(address), phone: phone.filter(|p| !p.trim().is_empty()), ..Default::default() })
}

/// The clinic of a visit and a doctor: `practitioner_id`, else the visit's own.
pub(crate) async fn letterhead(db: &Db, encounter_id: &str, practitioner_id: Option<&str>) -> Result<Letterhead> {
    let r: HeadRow = sqlx::query_as(&db.sql(
        "SELECT c.name, c.address, COALESCE(c.phone, c.phone_e164) AS phone, d.name AS doctor, d.qualification, d.speciality, d.registration_no, d.registration_council \
         FROM encounters e JOIN clinics c ON c.id = e.clinic_id LEFT JOIN practitioners d ON d.id = COALESCE(CAST(? AS TEXT), e.practitioner_id) WHERE e.id = ?",
    ))
    .bind(practitioner_id)
    .bind(encounter_id)
    .fetch_one(db.pool())
    .await?;
    let address = address_line(r.address);
    let filled = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let registration = filled(r.registration_no).map(|n| match filled(r.registration_council) {
        Some(c) => format!("{n} ({c})"),
        None => n,
    });
    Ok(Letterhead {
        clinic: r.name,
        address,
        phone: filled(r.phone),
        doctor: r.doctor,
        qualification: filled(r.qualification),
        speciality: filled(r.speciality),
        registration,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Consultation {
    pub letterhead: Letterhead,
    pub encounter: EncounterRow,
    pub phone: Option<String>,
    pub note: Option<Note>,
    pub vitals: Vec<Obs>,
    pub diagnoses: Vec<Condition>,
    pub problems: Vec<Condition>,
    /// Done for this patient in any visit, newest first.
    pub procedures: Vec<Procedure>,
    pub allergies: Vec<Allergy>,
    pub no_known_allergies: bool,
    /// This visit's prescription (once completed).
    pub medicines: Vec<RxLine>,
    /// The last prescription from an earlier visit.
    pub current_medicines: Vec<RxLine>,
    pub past: Vec<PastVisit>,
    /// What the patient answered while booking this visit.
    pub answers: Vec<clinicflow_domain::booking_steps::Answer>,
    pub follow_up: Option<FollowUp>,
    /// Lab orders and given reports, newest first.
    pub lab: Vec<super::lab::PatientLab>,
    /// Scans: booked, done or reported, newest first.
    pub scans: Vec<super::radiology::PatientScan>,
    /// Certificates and referrals, newest first.
    pub letters: super::letters::Letters,
}

async fn rx_lines(db: &Db, encounter_id: &str) -> Result<Vec<RxLine>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT i.medicine_id, i.medicine_name, i.frequency, i.duration_days, i.instructions FROM prescription_items i JOIN prescriptions r ON r.id = i.prescription_id \
         WHERE r.encounter_id = ? AND i.deleted_at IS NULL AND r.deleted_at IS NULL ORDER BY i.sort",
    ))
    .bind(encounter_id)
    .fetch_all(db.pool())
    .await?)
}

pub async fn consultation(db: &Db, encounter_id: &str) -> Result<Consultation> {
    let encounter = encounters::get(db, encounter_id).await?;
    let pid = encounter.patient_id.clone();
    let (phone, nka): (Option<String>, i64) =
        sqlx::query_as(&db.sql("SELECT phone_e164, no_known_allergies FROM patients WHERE id = ?")).bind(&pid).fetch_one(db.pool()).await?;
    let earlier: Vec<(String, String, Option<String>)> = sqlx::query_as(&db.sql(
        "SELECT e.id, e.visit_date, d.name FROM encounters e LEFT JOIN practitioners d ON d.id = e.practitioner_id \
         WHERE e.patient_id = ? AND e.id <> ? AND e.status = 'finished' AND e.deleted_at IS NULL ORDER BY e.visit_date DESC, e.created_at DESC LIMIT 10",
    ))
    .bind(&pid)
    .bind(encounter_id)
    .fetch_all(db.pool())
    .await?;
    let mut past = Vec::new();
    let mut current_medicines = Vec::new();
    for (id, date, doctor) in earlier {
        if current_medicines.is_empty() {
            current_medicines = rx_lines(db, &id).await?;
        }
        let diagnoses = diagnoses_of(db, &id).await?.into_iter().map(|c| c.text).collect();
        let complaint = current_note(db, &id).await?.and_then(|n| n.chief_complaint);
        past.push(PastVisit { encounter_id: id, visit_date: date, doctor_name: doctor, diagnoses, complaint });
    }
    let follow_up = sqlx::query_as(&db.sql("SELECT id, due_date, reason, status FROM follow_ups WHERE encounter_id = ? AND deleted_at IS NULL LIMIT 1"))
        .bind(encounter_id)
        .fetch_optional(db.pool())
        .await?;
    let told: Option<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT intake_answers FROM appointments WHERE encounter_id = ? AND deleted_at IS NULL LIMIT 1"))
            .bind(encounter_id)
            .fetch_optional(db.pool())
            .await?;
    Ok(Consultation {
        answers: super::bookings::answers_of(told.flatten().as_deref()),
        letterhead: letterhead(db, encounter_id, None).await?,
        phone,
        note: current_note(db, encounter_id).await?,
        vitals: vitals_of(db, encounter_id).await?,
        diagnoses: diagnoses_of(db, encounter_id).await?,
        problems: problems_of(db, &pid).await?,
        procedures: procedures_of(db, &pid).await?,
        allergies: allergies_of(db, &pid).await?,
        no_known_allergies: nka == 1,
        medicines: rx_lines(db, encounter_id).await?,
        current_medicines,
        past,
        follow_up,
        lab: super::lab::of_patient(db, &pid, 8).await?,
        scans: super::radiology::of_patient(db, &pid, 8).await?,
        letters: super::letters::of_patient(db, &pid).await?,
        encounter,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Complete {
    #[serde(default)]
    pub note: NoteIn,
    #[serde(default)]
    pub medicines: Vec<MedicineIn>,
    #[serde(default)]
    pub charges: Vec<ChargeIn>,
    /// Come back after this many days (None: no follow-up).
    #[serde(default)]
    pub follow_up_days: Option<i64>,
    /// The doctor saw the warnings and goes ahead.
    #[serde(default)]
    pub allergy_ok: bool,
    /// Lab tests (catalog ids) for this visit: one lab order, charged with the visit.
    #[serde(default)]
    pub lab_tests: Vec<String>,
    #[serde(default)]
    pub lab_urgent: bool,
    /// Scans (catalog ids) for this visit: one scan order, charged with the visit.
    #[serde(default)]
    pub scans: Vec<String>,
    #[serde(default)]
    pub scans_urgent: bool,
}

/// Complete the visit: the note becomes final, medicines go to the pharmacy and charges to billing (as Finish),
/// the follow-up is noted. Refused with the warnings when a medicine matches an allergy, goes over the most for
/// a day or is written next to one of its own kind, and `allergy_ok` is not set.
pub async fn complete(db: &Db, encounter_id: &str, c: &Complete, user: Option<&str>) -> Result<Consultation> {
    let e = encounters::get(db, encounter_id).await?;
    let known = known(db, &c.medicines).await?;
    let generics: Vec<Option<String>> = known.iter().map(|k| k.generic.clone()).collect();
    let warnings: Vec<String> = [
        ("Allergy warning", allergy_warnings(&allergies_of(db, &e.patient_id).await?, &c.medicines, &generics)),
        ("Dose warning", dose::over(&known, e.age)),
        ("Two alike", families::alike(&known)),
    ]
    .into_iter()
    .filter(|w| !w.1.is_empty())
    .map(|(what, list)| format!("{what}: {}", list.join("; ")))
    .collect();
    if !warnings.is_empty() && !c.allergy_ok {
        return Err(StoreError::Conflict(warnings.join(". ")));
    }
    let due = match c.follow_up_days {
        Some(d) if !(1..=365).contains(&d) => return Err(StoreError::Invalid("Follow-up: 1 day to 1 year".into())),
        Some(d) => Some(add_days(&today(), d).ok_or_else(|| StoreError::Invalid("Bad date".into()))?),
        None => None,
    };
    let mut tx = db.begin().await?;
    let e = encounters::row(&mut tx, encounter_id).await?;
    if e.status == "planned" {
        return Err(StoreError::Conflict("This visit is waiting to pay first".into()));
    }
    let mut n = draft_in(&mut tx, &e, user).await?;
    c.note.apply(&mut n);
    n.form = form_of(&mut tx, &c.note).await?;
    write_note(&mut tx, &n).await?;
    let now = now_ms();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "UPDATE clinical_notes SET status = 'final', finalized_by = ?, finalized_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    ))
    .bind(user)
    .bind(now)
    .bind(hlc)
    .bind(dev)
    .bind(&n.id)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("clinical_notes", &n.id, "update", &json!({"status": "final"})).await?;
    super::lab::order_from_visit(&mut tx, encounter_id, &c.lab_tests, c.lab_urgent, user).await?;
    super::radiology::order_from_visit(&mut tx, encounter_id, &c.scans, c.scans_urgent, user).await?;
    encounters::finish(&mut tx, encounter_id, &Finish { charges: c.charges.clone(), medicines: c.medicines.clone() }, user).await?;
    if let Some(due) = due {
        let id = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql(
            "INSERT INTO follow_ups (id, clinic_id, patient_id, encounter_id, practitioner_id, due_date, reason, status, created_by, created_at, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, 1, ?, ?)",
        ))
        .bind(&id)
        .bind(&e.clinic_id)
        .bind(&e.patient_id)
        .bind(encounter_id)
        .bind(&e.practitioner_id)
        .bind(&due)
        .bind(&n.assessment)
        .bind(user)
        .bind(now)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
        tx.log("follow_ups", &id, "insert", &json!({"encounter_id": encounter_id, "due_date": due})).await?;
    }
    if let Some(d) = &e.practitioner_id {
        super::letters::seen(&mut tx, &e.patient_id, d).await?;
    }
    let doctor = e.practitioner_name.clone().map(|d| format!(" with {d}")).unwrap_or_default();
    super::patient_messages::tell(
        &mut tx,
        super::patient_messages::Tell {
            event: "consultation.finalized",
            patient_id: &e.patient_id,
            clinic_id: Some(&e.clinic_id),
            detail: format!("your visit on {}{doctor}", super::patient_messages::when(&crate::today())),
            key: encounter_id.to_owned(),
        },
    )
    .await?;
    tx.commit().await?;
    consultation(db, encounter_id).await
}
