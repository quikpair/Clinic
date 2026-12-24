//! Feedback after a visit (today's spec §3.16; mock-up feedback-and-push.html, port step 9e): one rating per visit,
//! 1 to 5 with an optional comment, from the portal or WhatsApp. The clinic's Google review link is shown to everyone
//! who rates, not only to happy patients: Google does not allow choosing who is asked.

use super::lab::{V, insert};
use super::patients::normalize_phone;
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::new_id;
use serde::Serialize;

const REVIEW_URL: &str = "feedback.google_review_url";
/// A visit can be rated this long after it ended.
pub const RATE_WITHIN_MS: i64 = 30 * 86_400_000;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ToRate {
    pub encounter_id: String,
    pub day: String,
    pub doctor: Option<String>,
}

/// The patient's latest finished visit, when it is not rated yet.
pub async fn to_rate(db: &Db, patient_id: &str) -> Result<Option<ToRate>> {
    let row: Option<(String, String, Option<String>, i64)> = sqlx::query_as(&db.sql(
        "SELECT e.id, e.visit_date, d.name, CAST((SELECT COUNT(*) FROM visit_feedback f WHERE f.encounter_id = e.id) AS BIGINT) FROM encounters e \
         LEFT JOIN practitioners d ON d.id = e.practitioner_id WHERE e.patient_id = ? AND e.status = 'finished' AND e.practitioner_id IS NOT NULL \
         AND e.ended_at > ? AND e.deleted_at IS NULL ORDER BY e.ended_at DESC LIMIT 1",
    ))
    .bind(patient_id)
    .bind(now_ms() - RATE_WITHIN_MS)
    .fetch_optional(db.pool())
    .await?;
    Ok(row.filter(|r| r.3 == 0).map(|(encounter_id, day, doctor, _)| ToRate { encounter_id, day, doctor }))
}

/// Rate a visit of a patient registered with `phone`. `Conflict` when it was rated already.
pub async fn rate(db: &Db, phone: &str, encounter_id: &str, rating: i64, comment: Option<&str>, channel: &str) -> Result<()> {
    if !(1..=5).contains(&rating) {
        return Err(StoreError::Invalid("Choose 1 to 5 stars".into()));
    }
    let comment: Option<String> = comment.map(str::trim).filter(|c| !c.is_empty()).map(|c| c.chars().take(1000).collect());
    let mut tx = db.begin().await?;
    let visit: Option<(String, String, Option<String>)> = sqlx::query_as(&tx.sql(
        "SELECT e.clinic_id, e.patient_id, e.practitioner_id FROM encounters e JOIN patients p ON p.id = e.patient_id WHERE e.id = ? AND p.phone_e164 = ? \
         AND p.status = 'active' AND p.deleted_at IS NULL AND e.status = 'finished' AND e.ended_at > ? AND e.deleted_at IS NULL",
    ))
    .bind(encounter_id)
    .bind(normalize_phone(phone))
    .bind(now_ms() - RATE_WITHIN_MS)
    .fetch_optional(&mut *tx.tx)
    .await?;
    let (clinic, patient, doctor) = visit.ok_or(StoreError::NotFound)?;
    let before: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM visit_feedback WHERE encounter_id = ?"))
        .bind(encounter_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if before > 0 {
        return Err(StoreError::Conflict("You have already rated this visit. Thank you!".into()));
    }
    insert(
        &mut tx,
        "visit_feedback",
        &new_id(),
        &[
            ("clinic_id", V::T(Some(&clinic))),
            ("encounter_id", V::T(Some(encounter_id))),
            ("patient_id", V::T(Some(&patient))),
            ("practitioner_id", V::T(doctor.as_deref())),
            ("rating", V::N(Some(rating))),
            ("comment", V::T(comment.as_deref())),
            ("channel", V::T(Some(channel))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    tx.commit().await
}

/// Where patients can also review the clinic on Google, when the clinic has set it.
pub async fn review_url(db: &Db) -> Result<Option<String>> {
    let v: Option<String> = sqlx::query_scalar(&db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
        .bind(REVIEW_URL)
        .fetch_optional(db.pool())
        .await?;
    Ok(v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v)).filter(|v| !v.is_empty()))
}

/// Set (or clear, when empty) the Google review link.
pub async fn set_review_url(tx: &mut Tx, url: &str) -> Result<()> {
    let url = url.trim();
    let bad = !url.starts_with("https://") || url.len() > 500 || url.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>'));
    if !url.is_empty() && bad {
        return Err(StoreError::Invalid("Paste the whole link, starting with https://".into()));
    }
    tx.set_setting(REVIEW_URL, url).await
}

/// "4.6 of 5 (12)" from the sum of the ratings and how many there are.
pub fn average(sum: i64, count: i64) -> Option<String> {
    (count > 0).then(|| {
        let tenths = (sum * 10 + count / 2) / count;
        format!("{}.{} of 5 ({count})", tenths / 10, tenths % 10)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn averages_read_plainly() {
        assert_eq!(super::average(23, 5).as_deref(), Some("4.6 of 5 (5)"));
        assert_eq!(super::average(5, 1).as_deref(), Some("5.0 of 5 (1)"));
        assert_eq!(super::average(0, 0), None);
    }
}
