//! Patients registry.

use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::numbering;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Patient {
    pub id: String,
    pub mrn: String,
    pub name: String,
    pub phone: Option<String>,
    pub age: Option<i64>,
    pub sex: Option<String>,
    /// JSON array: `["Diabetic"]`
    pub flags: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewPatient {
    pub name: String,
    pub phone: Option<String>,
    pub age: Option<i64>,
    pub sex: Option<String>,
    #[serde(default)]
    pub flags: Vec<String>,
}

const COLS: &str = "id, mrn, name, phone, age, sex, flags";

/// Digits only, with India's 91 in front for 10-digit numbers (how WhatsApp sends them).
pub fn normalize_phone(p: &str) -> String {
    let d: String = p.chars().filter(char::is_ascii_digit).collect();
    if d.len() == 10 { format!("91{d}") } else { d }
}

pub async fn create(tx: &mut Tx, p: &NewPatient) -> Result<Patient> {
    let name = p.name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("Name is needed".into()));
    }
    let id = clinicflow_domain::new_id();
    let mrn = numbering::mrn(tx.next_number("mrn").await?);
    let phone = p.phone.as_deref().map(normalize_phone).filter(|s| !s.is_empty());
    let flags = serde_json::to_string(&p.flags).unwrap_or_else(|_| "[]".into());
    let q = tx.sql("INSERT INTO patients (id, mrn, name, phone, age, sex, flags, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(&mrn)
        .bind(name)
        .bind(&phone)
        .bind(p.age)
        .bind(&p.sex)
        .bind(&flags)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("patients", &id, "insert", &json!({"mrn": mrn, "name": name, "phone": phone, "age": p.age, "sex": p.sex, "flags": p.flags})).await?;
    Ok(Patient { id, mrn, name: name.into(), phone, age: p.age, sex: p.sex.clone(), flags })
}

pub async fn get(db: &Db, id: &str) -> Result<Patient> {
    sqlx::query_as(&db.sql(&format!("SELECT {COLS} FROM patients WHERE id = ? AND deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)
}

/// By name, phone (any part) or MRN. Newest first.
pub async fn search(db: &Db, q: &str, limit: i64) -> Result<Vec<Patient>> {
    let t = q.trim();
    if t.is_empty() {
        return Ok(sqlx::query_as(&db.sql(&format!("SELECT {COLS} FROM patients WHERE deleted_at IS NULL ORDER BY id DESC LIMIT ?")))
            .bind(limit)
            .fetch_all(db.pool())
            .await?);
    }
    let like = format!("%{}%", t.to_lowercase());
    let digits: String = t.chars().filter(char::is_ascii_digit).collect();
    let phone_like = if digits.len() >= 4 { format!("%{digits}%") } else { "~".into() };
    Ok(sqlx::query_as(&db.sql(&format!(
        "SELECT {COLS} FROM patients WHERE deleted_at IS NULL AND (LOWER(name) LIKE ? OR LOWER(mrn) LIKE ? OR phone LIKE ?) ORDER BY id DESC LIMIT ?"
    )))
    .bind(&like)
    .bind(&like)
    .bind(phone_like)
    .bind(limit)
    .fetch_all(db.pool())
    .await?)
}

pub async fn by_phone(db: &Db, phone: &str) -> Result<Vec<Patient>> {
    Ok(sqlx::query_as(&db.sql(&format!("SELECT {COLS} FROM patients WHERE phone = ? AND deleted_at IS NULL")))
        .bind(normalize_phone(phone))
        .fetch_all(db.pool())
        .await?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn phones() {
        assert_eq!(super::normalize_phone("98000 00001"), "919800000001");
        assert_eq!(super::normalize_phone("+91 98000-00001"), "919800000001");
    }
}
