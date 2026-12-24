//! What a patient agreed to, and who may read their medical record (mock-up doctor-tools.html; today's Consents and
//! ClinicalAccess). A record belongs to the clinics that saw the patient; anyone else in the company opens it with a
//! reason, for an hour, and the administrators are told.

use super::auth::User;
use super::lab::{V, insert};
use super::{notifications, patient_record};
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::{new_id, roles::Role};
use serde::Serialize;
use std::collections::BTreeSet;

/// (key, words, what counts until the patient decides)
pub const CONSENTS: [(&str, &str, bool); 3] = [
    ("visit_messages", "Messages about their visits", true),
    ("offers", "Offers and health camps", false),
    ("record_sharing", "Sharing the record with other hospitals", false),
];

#[derive(Debug, Clone, Serialize)]
pub struct Consent {
    pub kind: &'static str,
    pub label: &'static str,
    pub granted: bool,
    /// None: the patient has not decided.
    pub decided_at: Option<i64>,
    pub by: Option<String>,
    pub note: Option<String>,
}

/// The latest decision of each kind counts.
pub async fn consents(db: &Db, patient: &str) -> Result<Vec<Consent>> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, i64, i64, Option<String>, Option<String>)> = sqlx::query_as(&db.sql(
        "SELECT t.kind, t.granted, t.created_at, u.name, t.note FROM patient_consents t LEFT JOIN users u ON u.id = t.recorded_by \
         WHERE t.patient_id = ? AND t.deleted_at IS NULL ORDER BY t.created_at DESC, t.id DESC",
    ))
    .bind(patient)
    .fetch_all(db.pool())
    .await?;
    Ok(CONSENTS
        .iter()
        .map(|(kind, label, default)| match rows.iter().find(|r| r.0 == *kind) {
            Some((_, granted, at, by, note)) => Consent { kind, label, granted: *granted == 1, decided_at: Some(*at), by: by.clone(), note: note.clone() },
            None => Consent { kind, label, granted: *default, decided_at: None, by: None, note: None },
        })
        .collect())
}

pub async fn decide(db: &Db, patient: &str, kind: &str, granted: bool, note: Option<&str>, user: Option<&str>) -> Result<Vec<Consent>> {
    let Some((_, label, _)) = CONSENTS.iter().find(|c| c.0 == kind) else {
        return Err(StoreError::Invalid("Choose what the patient agreed to".into()));
    };
    let note: Option<String> = note.map(|n| n.trim().chars().take(200).collect()).filter(|n: &String| !n.is_empty());
    let mut tx = db.begin().await?;
    let found: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM patients WHERE id = ? AND deleted_at IS NULL"))
        .bind(patient)
        .fetch_one(&mut *tx.tx)
        .await?;
    if found == 0 {
        return Err(StoreError::NotFound);
    }
    insert(
        &mut tx,
        "patient_consents",
        &new_id(),
        &[
            ("patient_id", V::T(Some(patient))),
            ("kind", V::T(Some(kind))),
            ("granted", V::N(Some(i64::from(granted)))),
            ("note", V::T(note.as_deref())),
            ("recorded_by", V::T(user)),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    let said = format!("{}: {label}", if granted { "Agreed" } else { "Said no" });
    patient_record::log_in(&mut tx, patient, user, "change", Some(&said)).await?;
    tx.commit().await?;
    consents(db, patient).await
}

pub(crate) async fn agreed(tx: &mut Tx, patient: &str, kind: &str) -> Result<bool> {
    let last: Option<i64> = sqlx::query_scalar(
        &tx.sql("SELECT granted FROM patient_consents WHERE patient_id = ? AND kind = ? AND deleted_at IS NULL ORDER BY created_at DESC, id DESC LIMIT 1"),
    )
    .bind(patient)
    .bind(kind)
    .fetch_optional(&mut *tx.tx)
    .await?;
    Ok(last.map(|g| g == 1).unwrap_or_else(|| CONSENTS.iter().any(|c| c.0 == kind && c.2)))
}

// ---------------------------------------------------------------- who may read the medical record

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Care {
    pub open: bool,
    /// Opened with a reason, until then.
    pub until: Option<i64>,
}

const HOUR: i64 = 60 * 60_000;

/// Open when the patient has been seen at one of the user's clinics, or nowhere yet, or the user opened it with a
/// reason in the last hour.
pub async fn care(db: &Db, user: &User, patient: &str) -> Result<Care> {
    let open = Care { open: true, until: None };
    let seen: BTreeSet<String> = sqlx::query_scalar(&db.sql("SELECT clinic_id FROM patient_clinics WHERE patient_id = ? AND deleted_at IS NULL"))
        .bind(patient)
        .fetch_all(db.pool())
        .await?
        .into_iter()
        .collect();
    if seen.is_empty() {
        return Ok(open);
    }
    let roles: Vec<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT clinic_id FROM user_roles WHERE user_id = ? AND deleted_at IS NULL")).bind(&user.id).fetch_all(db.pool()).await?;
    let at: Vec<String> =
        sqlx::query_scalar(&db.sql("SELECT clinic_id FROM user_clinics WHERE user_id = ? AND deleted_at IS NULL")).bind(&user.id).fetch_all(db.pool()).await?;
    // A role without a clinic is for the whole company.
    if roles.iter().any(Option::is_none) || roles.iter().flatten().chain(&at).any(|c| seen.contains(c)) {
        return Ok(open);
    }
    let until: Option<i64> = sqlx::query_scalar(
        &db.sql("SELECT expires_at FROM record_access_grants WHERE patient_id = ? AND user_id = ? AND expires_at > ? AND deleted_at IS NULL ORDER BY expires_at DESC LIMIT 1"),
    )
    .bind(patient)
    .bind(&user.id)
    .bind(now_ms())
    .fetch_optional(db.pool())
    .await?;
    Ok(Care { open: until.is_some(), until })
}

/// Open a closed record for an hour. The reason stays in "Who opened", and the administrators get a notification.
pub async fn open_with_reason(db: &Db, user: &User, patient: &str, reason: &str) -> Result<Care> {
    let reason = reason.trim();
    if reason.chars().count() < 10 || reason.chars().count() > 300 {
        return Err(StoreError::Invalid("Write why you need this record, at least 10 letters".into()));
    }
    let now = care(db, user, patient).await?;
    if now.open {
        return Ok(now);
    }
    let mut tx = db.begin().await?;
    let name: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT full_name FROM patients WHERE id = ? AND deleted_at IS NULL")).bind(patient).fetch_optional(&mut *tx.tx).await?;
    let name = name.ok_or(StoreError::NotFound)?;
    let at = now_ms();
    insert(
        &mut tx,
        "record_access_grants",
        &new_id(),
        &[
            ("patient_id", V::T(Some(patient))),
            ("user_id", V::T(Some(&user.id))),
            ("reason", V::T(Some(reason))),
            ("created_at", V::N(Some(at))),
            ("expires_at", V::N(Some(at + HOUR))),
        ],
    )
    .await?;
    patient_record::log_in(&mut tx, patient, Some(&user.id), "reason", Some(&format!("Opened another clinic's record: {reason}"))).await?;
    let clinics: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM patient_clinics WHERE patient_id = ? AND deleted_at IS NULL"))
        .bind(patient)
        .fetch_all(&mut *tx.tx)
        .await?;
    // The company's administrators once, and those of the clinics whose patient this is.
    let mut told = BTreeSet::new();
    for c in &clinics {
        for (id, clinic) in admins(&mut tx, c).await? {
            if id != user.id && told.insert(id.clone()) {
                let n = notifications::New {
                    to: notifications::To::User(&id),
                    clinic_id: clinic.as_deref(),
                    kind: "record.opened",
                    title: format!("{} opened {name}'s record", user.name),
                    body: reason.to_owned(),
                    action_url: None,
                    urgent: true,
                };
                notifications::notify(&mut tx, n).await?;
            }
        }
    }
    tx.commit().await?;
    care(db, user, patient).await
}

async fn admins(tx: &mut Tx, clinic: &str) -> Result<Vec<(String, Option<String>)>> {
    Ok(sqlx::query_as(&tx.sql(
        "SELECT DISTINCT u.id, ur.clinic_id FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE r.key IN (?, ?) AND (ur.clinic_id = ? OR ur.clinic_id IS NULL) AND u.status = 'active' AND u.deleted_at IS NULL AND ur.deleted_at IS NULL",
    ))
    .bind(Role::CompanyAdmin.as_str())
    .bind(Role::ClinicAdmin.as_str())
    .bind(clinic)
    .fetch_all(&mut *tx.tx)
    .await?)
}
