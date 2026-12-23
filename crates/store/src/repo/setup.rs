//! A new company's first data (super admin › New company): organization settings, the first clinic and the company
//! admin (owner) login. Runs once, on an empty company database.

use super::{auth, demo::put};
use crate::{Db, Result, StoreError, now_ms};
use clinicflow_domain::roles::Role;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Clone, Deserialize)]
pub struct Company {
    /// Company name (organization.name), e.g. "Al Shifa Clinics".
    pub name: String,
    /// Short organization code used in MRNs, e.g. "ASC".
    pub code: String,
    pub clinic_name: String,
    /// Short clinic code used in visit, invoice and prescription numbers, e.g. "PMN".
    pub clinic_code: String,
    pub owner_name: String,
    pub owner_email: String,
    pub owner_password: String,
}

/// Upper-case letters and digits, 2–6 characters.
pub fn valid_code(code: &str) -> bool {
    (2..=6).contains(&code.len()) && code.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

impl Company {
    pub fn check(&self) -> Result<()> {
        let bad = |m: &str| Err(StoreError::Invalid(m.into()));
        if self.name.trim().is_empty() || self.clinic_name.trim().is_empty() || self.owner_name.trim().is_empty() {
            return bad("Fill in the company, clinic and owner names");
        }
        if !valid_code(&self.code) || !valid_code(&self.clinic_code) {
            return bad("Codes are 2–6 capital letters or digits (e.g. ASC, PMN)");
        }
        if !self.owner_email.contains('@') {
            return bad("Owner email is not valid");
        }
        if self.owner_password.chars().count() < 8 {
            return bad("Owner password needs at least 8 characters");
        }
        Ok(())
    }
}

/// Fill an empty company database. Returns the owner's user id.
pub async fn company(db: &Db, c: &Company) -> Result<String> {
    c.check()?;
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(db.pool()).await?;
    if users > 0 {
        return Err(StoreError::Conflict("This company database already has users".into()));
    }
    let mut tx = db.begin().await?;
    tx.set_setting("organization.code", &c.code).await?;
    tx.set_setting("organization.name", c.name.trim()).await?;
    let clinic = clinicflow_domain::new_id();
    put(
        &mut tx,
        "clinics",
        "id, code, name, timezone, token_settings, status, created_at",
        vec![
            json!(clinic),
            json!(c.clinic_code),
            json!(c.clinic_name.trim()),
            json!("Asia/Kolkata"),
            json!(r#"{"pad":2,"call_order":"booked"}"#),
            json!("active"),
            json!(now_ms()),
        ],
    )
    .await?;
    let owner = auth::create_user(&mut tx, &c.owner_email, c.owner_name.trim(), Role::CompanyAdmin, &c.owner_password, Some(&clinic)).await?;
    tx.commit().await?;
    Ok(owner)
}
