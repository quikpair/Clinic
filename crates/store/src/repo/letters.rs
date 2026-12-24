//! Medical certificates and referral letters from a visit (mock-up certificates-referrals.html, port step 5b).
//! The doctor who writes one signs it. A mistake is cancelled with a reason, never deleted or changed.
//! A referral to a doctor of this company tells them, and is "seen" once they finish a visit with the patient.

use super::clinical::{Letterhead, letterhead};
use super::lab::{V, insert, update};
use super::notifications::{self, New, To};
use super::{doctors, encounters};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::booking::{add_days, weekday};
use clinicflow_domain::{new_id, numbering};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CertificateIn {
    /// sick_leave, fitness or general.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub from_date: Option<String>,
    #[serde(default)]
    pub to_date: Option<String>,
    #[serde(default)]
    pub diagnosis: Option<String>,
    #[serde(default)]
    pub remarks: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReferralIn {
    /// A doctor of this company; otherwise `to_external`.
    #[serde(default)]
    pub to_practitioner_id: Option<String>,
    #[serde(default)]
    pub to_external: Option<String>,
    #[serde(default)]
    pub specialty: Option<String>,
    pub reason: String,
    #[serde(default)]
    pub urgent: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Certificate {
    pub id: String,
    pub encounter_id: String,
    #[serde(skip)]
    pub practitioner_id: String,
    pub certificate_no: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub visit_date: String,
    pub from_date: Option<String>,
    pub to_date: Option<String>,
    pub diagnosis: Option<String>,
    pub remarks: Option<String>,
    pub issued_day: String,
    pub cancel_reason: Option<String>,
    #[sqlx(skip)]
    pub head: Letterhead,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Referral {
    pub id: String,
    pub encounter_id: String,
    #[serde(skip)]
    pub from_practitioner_id: String,
    pub to_name: String,
    pub specialty: Option<String>,
    pub reason: String,
    pub diagnosis: Option<String>,
    pub urgency: String,
    pub status: String,
    pub issued_day: String,
    pub cancel_reason: Option<String>,
    #[sqlx(skip)]
    pub head: Letterhead,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Letters {
    pub certificates: Vec<Certificate>,
    pub referrals: Vec<Referral>,
}

fn text(s: &Option<String>, max: usize, what: &str) -> Result<Option<String>> {
    match s.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.chars().count() > max => Err(StoreError::Invalid(format!("{what}: at most {max} letters"))),
        s => Ok(s.map(String::from)),
    }
}

fn day(s: &Option<String>, what: &str) -> Result<Option<String>> {
    match s.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        // The same day back means it is a real date, written the usual way.
        Some(d) if weekday(d).is_some() && add_days(d, 0).as_deref() == Some(d) => Ok(Some(d.to_owned())),
        Some(_) => Err(StoreError::Invalid(format!("{what}: pick a date"))),
    }
}

/// Everything written for this patient, newest first (the last 10 of each).
pub async fn of_patient(db: &Db, patient_id: &str) -> Result<Letters> {
    let mut certificates: Vec<Certificate> = sqlx::query_as(&db.sql(
        "SELECT c.id, c.encounter_id, c.practitioner_id, c.certificate_no, c.type, e.visit_date, c.from_date, c.to_date, c.diagnosis, c.remarks, c.issued_day, c.cancel_reason \
         FROM certificates c JOIN encounters e ON e.id = c.encounter_id WHERE c.patient_id = ? AND c.deleted_at IS NULL ORDER BY c.created_at DESC, c.id DESC LIMIT 10",
    ))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?;
    for c in &mut certificates {
        c.head = letterhead(db, &c.encounter_id, Some(&c.practitioner_id)).await?;
    }
    let mut referrals: Vec<Referral> = sqlx::query_as(&db.sql(
        "SELECT r.id, r.encounter_id, r.from_practitioner_id, COALESCE(d.name, r.to_external, '') AS to_name, COALESCE(r.specialty, d.speciality) AS specialty, r.reason, r.diagnosis, \
         r.urgency, r.status, r.issued_day, r.cancel_reason FROM referrals r LEFT JOIN practitioners d ON d.id = r.to_practitioner_id \
         WHERE r.patient_id = ? AND r.deleted_at IS NULL ORDER BY r.created_at DESC, r.id DESC LIMIT 10",
    ))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?;
    for r in &mut referrals {
        r.head = letterhead(db, &r.encounter_id, Some(&r.from_practitioner_id)).await?;
    }
    Ok(Letters { certificates, referrals })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Colleague {
    pub id: String,
    pub name: String,
    pub speciality: Option<String>,
    /// 1 when they sign in here, so they can be told.
    pub has_login: i64,
}

/// Doctors a patient can be referred to: the company's active doctors, without the one asking.
pub async fn colleagues(db: &Db, user_id: &str) -> Result<Vec<Colleague>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT id, name, speciality, CAST(CASE WHEN user_id IS NULL THEN 0 ELSE 1 END AS BIGINT) AS has_login FROM practitioners WHERE status = 'active' AND deleted_at IS NULL AND (user_id IS NULL OR user_id <> ?) ORDER BY name",
    ))
    .bind(user_id)
    .fetch_all(db.pool())
    .await?)
}

/// The visit, and the doctor who signs: the one signed in, else the visit's doctor.
async fn signer(db: &Db, encounter_id: &str, user_id: &str) -> Result<(encounters::EncounterRow, String, String)> {
    let e = encounters::get(db, encounter_id).await?;
    if !matches!(e.status.as_str(), "in_progress" | "arrived" | "triaged" | "finished") {
        return Err(StoreError::Conflict("The visit has not started, or was cancelled".into()));
    }
    let (id, name) = match doctors::doctor_of_user(db, user_id).await? {
        Some(d) => (d.id, d.name),
        None => match (e.practitioner_id.clone(), e.practitioner_name.clone()) {
            (Some(id), Some(name)) => (id, name),
            _ => return Err(StoreError::Invalid("This visit has no doctor to sign it".into())),
        },
    };
    Ok((e, id, name))
}

pub async fn certificate(db: &Db, encounter_id: &str, c: &CertificateIn, user_id: &str) -> Result<String> {
    let (from, to) = (day(&c.from_date, "From")?, day(&c.to_date, "Until")?);
    let (from, to) = match c.kind.as_str() {
        "sick_leave" => match (from, to) {
            (Some(f), Some(t)) if t < f => return Err(StoreError::Invalid("The rest ends before it starts".into())),
            (Some(f), Some(t)) if add_days(&f, 366).is_none_or(|last| t > last) => {
                return Err(StoreError::Invalid("Rest for more than a year: check the dates".into()));
            }
            (Some(f), Some(t)) => (Some(f), Some(t)),
            _ => return Err(StoreError::Invalid("Pick the first and last day of rest".into())),
        },
        "fitness" => (from, None),
        "general" => (None, None),
        _ => return Err(StoreError::Invalid("Pick the kind of certificate".into())),
    };
    let diagnosis = if c.kind == "sick_leave" { text(&c.diagnosis, 255, "Illness")? } else { None };
    let remarks = text(&c.remarks, 2000, "Remarks")?;
    if c.kind == "general" && remarks.is_none() {
        return Err(StoreError::Invalid("Write what the certificate should say".into()));
    }
    let (e, doctor, _) = signer(db, encounter_id, user_id).await?;
    let mut tx = db.begin().await?;
    let no = tx.issue_number(numbering::CERTIFICATE, &e.clinic_id).await?;
    let id = new_id();
    insert(
        &mut tx,
        "certificates",
        &id,
        &[
            ("clinic_id", V::T(Some(&e.clinic_id))),
            ("patient_id", V::T(Some(&e.patient_id))),
            ("encounter_id", V::T(Some(encounter_id))),
            ("practitioner_id", V::T(Some(&doctor))),
            ("certificate_no", V::T(Some(&no))),
            ("type", V::T(Some(&c.kind))),
            ("from_date", V::T(from.as_deref())),
            ("to_date", V::T(to.as_deref())),
            ("diagnosis", V::T(diagnosis.as_deref())),
            ("remarks", V::T(remarks.as_deref())),
            ("issued_day", V::T(Some(&today()))),
            ("issued_by", V::T(Some(user_id))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn refer(db: &Db, encounter_id: &str, r: &ReferralIn, user_id: &str) -> Result<String> {
    let reason = text(&Some(r.reason.clone()), 500, "Why")?.ok_or_else(|| StoreError::Invalid("Write why you are referring the patient".into()))?;
    let specialty = text(&r.specialty, 80, "Speciality")?;
    let (e, from, from_name) = signer(db, encounter_id, user_id).await?;
    let to = r.to_practitioner_id.as_deref().filter(|s| !s.is_empty());
    let outside = if to.is_none() { text(&r.to_external, 160, "Doctor or hospital")? } else { None };
    if to.is_none() && outside.is_none() {
        return Err(StoreError::Invalid("Who are you referring to?".into()));
    }
    if to == Some(from.as_str()) {
        return Err(StoreError::Invalid("Pick another doctor".into()));
    }
    let diagnosis = super::clinical::diagnoses_of(db, encounter_id).await?.into_iter().map(|d| d.text).collect::<Vec<_>>().join(", ");
    let mut tx = db.begin().await?;
    let login: Option<String> = match to {
        None => None,
        Some(id) => {
            sqlx::query_scalar::<_, Option<String>>(&tx.sql("SELECT user_id FROM practitioners WHERE id = ? AND status = 'active' AND deleted_at IS NULL"))
                .bind(id)
                .fetch_optional(&mut *tx.tx)
                .await?
                .ok_or_else(|| StoreError::Invalid("Pick the doctor".into()))?
        }
    };
    let id = new_id();
    insert(
        &mut tx,
        "referrals",
        &id,
        &[
            ("clinic_id", V::T(Some(&e.clinic_id))),
            ("patient_id", V::T(Some(&e.patient_id))),
            ("encounter_id", V::T(Some(encounter_id))),
            ("from_practitioner_id", V::T(Some(&from))),
            ("to_practitioner_id", V::T(to)),
            ("to_external", V::T(outside.as_deref())),
            ("specialty", V::T(specialty.as_deref())),
            ("reason", V::T(Some(&reason))),
            ("diagnosis", V::T(Some(diagnosis.as_str()).filter(|d| !d.is_empty()))),
            ("urgency", V::T(Some(if r.urgent { "urgent" } else { "routine" }))),
            ("status", V::T(Some("sent"))),
            ("issued_day", V::T(Some(&today()))),
            ("created_by", V::T(Some(user_id))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    if let Some(u) = &login {
        notifications::notify(
            &mut tx,
            New {
                to: To::User(u),
                clinic_id: Some(&e.clinic_id),
                kind: "referral.received",
                title: format!("{from_name} referred {} to you", e.patient_name),
                body: format!("{} · {reason}", e.mrn),
                action_url: Some("/consult".into()),
                urgent: r.urgent,
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Certificate,
    Referral,
}

/// Cancel one that was a mistake. A referral already seen stays as it is.
pub async fn cancel(db: &Db, kind: Kind, id: &str, reason: &str, user_id: &str) -> Result<()> {
    let reason = text(&Some(reason.to_owned()), 255, "Reason")?.ok_or_else(|| StoreError::Invalid("Say why it is cancelled".into()))?;
    let mut tx = db.begin().await?;
    let (table, open) = match kind {
        Kind::Certificate => ("certificates", "cancel_reason IS NULL"),
        Kind::Referral => ("referrals", "status = 'sent'"),
    };
    let found: Option<String> = sqlx::query_scalar(&tx.sql(&format!("SELECT id FROM {table} WHERE id = ? AND deleted_at IS NULL AND {open}")))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    if found.is_none() {
        return Err(StoreError::Conflict("It was already cancelled, or the patient has been seen".into()));
    }
    let mut cols = vec![("cancel_reason", V::T(Some(reason.as_str()))), ("cancelled_by", V::T(Some(user_id)))];
    if kind == Kind::Referral {
        cols.push(("status", V::T(Some("cancelled"))));
    }
    update(&mut tx, table, id, &cols).await?;
    tx.commit().await
}

/// The doctor finished a visit with the patient: referrals to them are seen.
pub(crate) async fn seen(tx: &mut Tx, patient_id: &str, practitioner_id: &str) -> Result<()> {
    let ids: Vec<String> =
        sqlx::query_scalar(&tx.sql("SELECT id FROM referrals WHERE patient_id = ? AND to_practitioner_id = ? AND status = 'sent' AND deleted_at IS NULL"))
            .bind(patient_id)
            .bind(practitioner_id)
            .fetch_all(&mut *tx.tx)
            .await?;
    for id in ids {
        update(tx, "referrals", &id, &[("status", V::T(Some("seen")))]).await?;
    }
    Ok(())
}
