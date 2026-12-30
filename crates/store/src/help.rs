//! Super admin opening a company to help (today's impersonation): as one of its staff, with a reason, by a code that
//! works once within a minute. Looking only unless asked otherwise; the company sees it in Settings › Activity.

use crate::platform::{Admin, audit};
use crate::repo::auth::{self, User};
use crate::tenants::{Tenant, Tenants};
use crate::{Db, Result, StoreError, now_ms};
use serde::Serialize;
use serde_json::json;

const CODE_MS: i64 = 60_000;
const LOOK_MS: i64 = 60 * 60_000;
const CHANGE_MS: i64 = 30 * 60_000;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub email: String,
}

/// Whom to open the company as.
pub async fn people(db: &Db) -> Result<Vec<Person>> {
    Ok(sqlx::query_as("SELECT id, name, email FROM users WHERE status = 'active' AND can_sign_in = 1 AND deleted_at IS NULL ORDER BY name")
        .fetch_all(db.pool())
        .await?)
}

pub async fn ticket(tenants: &Tenants, admin: &Admin, tenant: &str, user: &str, reason: &str, change: bool) -> Result<String> {
    let reason = reason.trim();
    if reason.len() < 5 {
        return Err(StoreError::Invalid("Write why you open it".into()));
    }
    let t = tenants.by_id(tenant).await?;
    if t.status != "active" {
        return Err(StoreError::Conflict("The company is not active".into()));
    }
    let who = people(&tenants.db(&t).await?).await?.into_iter().find(|p| p.id == user).ok_or(StoreError::NotFound)?;
    let c = tenants.control();
    let code = auth::new_token();
    sqlx::query(&c.sql("DELETE FROM help_tickets WHERE expires_at < ?")).bind(now_ms()).execute(c.pool()).await?;
    sqlx::query(&c.sql("INSERT INTO help_tickets (code_hash, tenant_id, user_id, admin_id, helper, read_only, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?)"))
        .bind(auth::token_hash(&code))
        .bind(tenant)
        .bind(user)
        .bind(&admin.id)
        .bind(&admin.name)
        .bind(i64::from(!change))
        .bind(now_ms() + CODE_MS)
        .execute(c.pool())
        .await?;
    let how = if change { "may change things" } else { "looking only" };
    let detail: String = format!("as {} ({how}): {reason}", who.name).chars().take(500).collect();
    audit(c, Some(&admin.id), "company.help", Some(tenant), &detail).await?;
    // The company sees who and why, even if the code is never used.
    let mut tx = tenants.db(&t).await?.acting(&acting(&admin.name)).begin().await?;
    tx.log("help_sessions", user, "open", &json!({"detail": detail})).await?;
    tx.commit().await?;
    Ok(code)
}

/// How the helper is written in the activity log.
pub(crate) const TEAM: &str = "help:";

pub fn acting(helper: &str) -> String {
    format!("{TEAM}{helper}")
}

pub async fn open(tenants: &Tenants, code: &str) -> Result<(Tenant, String, User)> {
    let c = tenants.control();
    let wrong = || StoreError::Invalid("This link has ended. Open the company again from super admin.".into());
    let row: Option<(String, String, String, i64)> =
        sqlx::query_as(&c.sql("DELETE FROM help_tickets WHERE code_hash = ? AND expires_at > ? RETURNING tenant_id, user_id, helper, read_only"))
            .bind(auth::token_hash(code))
            .bind(now_ms())
            .fetch_optional(c.pool())
            .await?;
    let (tenant, user, helper, read_only) = row.ok_or_else(wrong)?;
    let t = tenants.by_id(&tenant).await?;
    let db = tenants.db(&t).await?;
    let token = auth::help_session(&db, &user, &helper, read_only == 1, if read_only == 1 { LOOK_MS } else { CHANGE_MS }).await?;
    let u = auth::user_by_token(&db, &token).await?;
    Ok((t, token, u))
}
