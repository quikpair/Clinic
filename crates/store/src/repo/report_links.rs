//! A private link to a lab report, to give to the patient (today's share-link). It works for 7 days without signing in,
//! always opens the newest given report, and staff can stop it. Only a hash of the code in the link is kept.

use super::{auth, patient_record, portal};
use crate::{Db, Result, StoreError, now_ms};
use serde::Serialize;

const DAYS: i64 = 7;

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    /// The secret part of the address, shown once.
    pub token: String,
    pub expires_at: i64,
}

async fn patient_of(db: &Db, order_id: &str) -> Result<String> {
    let q = db.sql("SELECT patient_id FROM lab_orders WHERE id = ? AND deleted_at IS NULL");
    sqlx::query_scalar(&q).bind(order_id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

pub async fn make(db: &Db, order_id: &str, user_id: &str) -> Result<Link> {
    let patient = patient_of(db, order_id).await?;
    let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM lab_reports WHERE lab_order_id = ? AND status IN ('final', 'amended') AND deleted_at IS NULL");
    let given: i64 = sqlx::query_scalar(&q).bind(order_id).fetch_one(db.pool()).await?;
    if given == 0 {
        return Err(StoreError::Conflict("Give the report first, then share it".into()));
    }
    let (token, now) = (auth::new_token(), now_ms());
    sqlx::query(&db.sql("DELETE FROM report_links WHERE expires_at < ?")).bind(now).execute(db.pool()).await?;
    let q = db.sql("INSERT INTO report_links (token_hash, lab_order_id, created_by, created_at, expires_at) VALUES (?, ?, ?, ?, ?)");
    let expires_at = now + DAYS * 86_400_000;
    sqlx::query(&q).bind(auth::token_hash(&token)).bind(order_id).bind(user_id).bind(now).bind(expires_at).execute(db.pool()).await?;
    patient_record::log_access(db, &patient, Some(user_id), "export", Some("Made a link to share the lab report")).await?;
    Ok(Link { token, expires_at })
}

/// Links to this report that still work.
pub async fn working(db: &Db, order_id: &str) -> Result<i64> {
    let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM report_links WHERE lab_order_id = ? AND expires_at > ?");
    Ok(sqlx::query_scalar(&q).bind(order_id).bind(now_ms()).fetch_one(db.pool()).await?)
}

/// Stop every link to this report, for one sent to the wrong person.
pub async fn stop(db: &Db, order_id: &str, user_id: &str) -> Result<()> {
    let patient = patient_of(db, order_id).await?;
    let gone = sqlx::query(&db.sql("DELETE FROM report_links WHERE lab_order_id = ?")).bind(order_id).execute(db.pool()).await?.rows_affected();
    if gone > 0 {
        patient_record::log_access(db, &patient, Some(user_id), "export", Some("Stopped the links to the lab report")).await?;
    }
    Ok(())
}

/// What the link shows. The same answer for a wrong, stopped or old one.
pub async fn open(db: &Db, token: &str) -> Result<portal::Opened> {
    let q = db.sql("SELECT lab_order_id FROM report_links WHERE token_hash = ? AND expires_at > ?");
    let order: Option<String> = sqlx::query_scalar(&q).bind(auth::token_hash(token)).bind(now_ms()).fetch_optional(db.pool()).await?;
    let order = order.ok_or(StoreError::NotFound)?;
    let patient = patient_of(db, &order).await?;
    portal::opened(db, &patient, "lab", &order, "with the shared link").await
}
