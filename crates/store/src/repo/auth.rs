//! Staff accounts, roles and sign-in sessions (today's `users`, `roles`, `user_roles`, `user_clinics`).
//! Passwords: Argon2id. Session tokens: random, stored only as a SHA-256 hash.

use crate::{Db, Result, StoreError, Tx, now_ms};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use clinicflow_domain::roles::Role;
use rand::RngCore;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

pub const SESSION_MS: i64 = 12 * 3600 * 1000;

#[derive(sqlx::FromRow)]
struct UserRow {
    id: String,
    email: String,
    name: String,
}

/// A signed-in staff member with their roles and default clinic.
#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: String,
    /// Main role (the first of `roles` in [`Role::ALL`] order); screens pick their home page from it.
    pub role: String,
    pub roles: Vec<String>,
    pub clinic_id: Option<String>,
    /// What the user may do: their roles' permissions, with the company's changes (Settings › Roles).
    #[serde(default)]
    pub permissions: Vec<String>,
}

impl User {
    pub fn role_list(&self) -> Vec<Role> {
        self.roles.iter().filter_map(|r| Role::parse(r)).collect()
    }
    pub fn role(&self) -> Role {
        Role::parse(&self.role).unwrap_or(Role::Nurse)
    }
    pub fn is_admin(&self) -> bool {
        self.role_list().iter().any(|r| r.is_admin())
    }
    pub fn may(&self, p: clinicflow_domain::roles::Permission) -> bool {
        self.permissions.iter().any(|x| x == p.as_str())
    }
}

pub fn hash_password(pw: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default().hash_password(pw.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| StoreError::Invalid(e.to_string()))
}

pub(crate) fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
}

pub(crate) fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Make sure the role exists (a system role) and return its id.
pub async fn ensure_role(tx: &mut Tx, role: Role) -> Result<String> {
    let found: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM roles WHERE key = ?")).bind(role.as_str()).fetch_optional(&mut *tx.tx).await?;
    if let Some(id) = found {
        return Ok(id);
    }
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql("INSERT INTO roles (id, key, name, is_system, version, updated_at, updated_by_device) VALUES (?, ?, ?, 1, 1, ?, ?)"))
        .bind(&id)
        .bind(role.as_str())
        .bind(role.label())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("roles", &id, "insert", &json!({"key": role.as_str()})).await?;
    Ok(id)
}

/// Give a user a role, for one clinic or (`None`) the whole organization.
pub async fn grant(tx: &mut Tx, user_id: &str, role: Role, clinic_id: Option<&str>) -> Result<()> {
    let role_id = ensure_role(tx, role).await?;
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql(
        "INSERT INTO user_roles (id, user_id, role_id, clinic_id, clinic_key, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 1, ?, ?) \
         ON CONFLICT (user_id, role_id, clinic_key) DO NOTHING",
    );
    sqlx::query(&q).bind(&id).bind(user_id).bind(&role_id).bind(clinic_id).bind(clinic_id.unwrap_or("")).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    tx.log("user_roles", &id, "insert", &json!({"user_id": user_id, "role": role.as_str(), "clinic_id": clinic_id})).await
}

pub async fn create_user(tx: &mut Tx, email: &str, name: &str, role: Role, password: &str, clinic_id: Option<&str>) -> Result<String> {
    if password.len() < 8 {
        return Err(StoreError::Invalid("Password must be at least 8 characters".into()));
    }
    let id = clinicflow_domain::new_id();
    let hash = hash_password(password)?;
    let q = tx.sql(
        "INSERT INTO users (id, name, email, password_hash, status, created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 'active', ?, 1, ?, ?)",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q).bind(&id).bind(name).bind(email.to_lowercase()).bind(hash).bind(now_ms()).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    // The password hash never goes into the change log.
    tx.log("users", &id, "insert", &json!({"email": email, "name": name})).await?;
    if let Some(c) = clinic_id {
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql("INSERT INTO user_clinics (user_id, clinic_id, is_default, version, updated_at, updated_by_device) VALUES (?, ?, 1, 1, ?, ?)"))
            .bind(&id)
            .bind(c)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("user_clinics", &id, "insert", &json!({"clinic_id": c})).await?;
    }
    grant(tx, &id, role, if role == Role::CompanyAdmin { None } else { clinic_id }).await?;
    Ok(id)
}

/// Active users holding a role (notifications sent to a role go to each of them).
pub async fn users_with_role(tx: &mut Tx, role: Role) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(&tx.sql(
        "SELECT DISTINCT u.id FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE r.key = ? AND u.status = 'active' AND u.deleted_at IS NULL AND ur.deleted_at IS NULL",
    ))
    .bind(role.as_str())
    .fetch_all(&mut *tx.tx)
    .await?)
}

/// Check the password and open a session. Returns the raw token (shown once) and the user.
/// The same error for a wrong email and a wrong password, so accounts cannot be guessed.
pub async fn login(db: &Db, email: &str, password: &str, device_id: &str) -> Result<(String, User)> {
    let row: Option<(String, String)> =
        sqlx::query_as(&db.sql("SELECT id, password_hash FROM users WHERE email = ? AND status = 'active' AND deleted_at IS NULL"))
            .bind(email.trim().to_lowercase())
            .fetch_optional(db.pool())
            .await?;
    let id = match row {
        Some((id, hash)) if verify_password(password, &hash) => id,
        Some(_) => return Err(StoreError::Invalid("Wrong email or password".into())),
        None => {
            // Spend the same time on unknown emails, so accounts cannot be found by timing.
            static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let _ = verify_password(password, DUMMY.get_or_init(|| hash_password("not-a-real-password").unwrap_or_default()));
            return Err(StoreError::Invalid("Wrong email or password".into()));
        }
    };
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let now = now_ms();
    sqlx::query(&db.sql("INSERT INTO sessions (token_hash, user_id, device_id, created_at, expires_at) VALUES (?, ?, ?, ?, ?)"))
        .bind(token_hash(&token))
        .bind(&id)
        .bind(device_id)
        .bind(now)
        .bind(now + SESSION_MS)
        .execute(db.pool())
        .await?;
    sqlx::query(&db.sql("UPDATE users SET last_login_at = ? WHERE id = ?")).bind(now).bind(&id).execute(db.pool()).await?;
    let user = user_by_id(db, &id).await?;
    Ok((token, user))
}

pub async fn user_by_token(db: &Db, token: &str) -> Result<User> {
    let id: Option<String> = sqlx::query_scalar(&db.sql(
        "SELECT u.id FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ? AND s.expires_at > ? AND u.status = 'active' AND u.deleted_at IS NULL",
    ))
    .bind(token_hash(token))
    .bind(now_ms())
    .fetch_optional(db.pool())
    .await?;
    user_by_id(db, &id.ok_or(StoreError::NotFound)?).await
}

pub async fn user_by_id(db: &Db, id: &str) -> Result<User> {
    let u: UserRow =
        sqlx::query_as(&db.sql("SELECT id, email, name FROM users WHERE id = ?")).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    let keys: Vec<String> = sqlx::query_scalar(
        &db.sql("SELECT DISTINCT r.key FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ? AND ur.deleted_at IS NULL"),
    )
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let roles: Vec<String> = Role::ALL.iter().map(|r| r.as_str()).filter(|k| keys.iter().any(|x| x == k)).map(String::from).collect();
    let clinic_id: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT clinic_id FROM user_clinics WHERE user_id = ? AND deleted_at IS NULL ORDER BY is_default DESC LIMIT 1"))
            .bind(id)
            .fetch_optional(db.pool())
            .await?;
    let role_list: Vec<Role> = roles.iter().filter_map(|r| Role::parse(r)).collect();
    let permissions = permissions_of(db, &role_list).await?.into_iter().map(|p| p.as_str().to_owned()).collect();
    Ok(User { id: u.id, email: u.email, name: u.name, role: roles.first().cloned().unwrap_or_default(), roles, clinic_id, permissions })
}

pub async fn logout(db: &Db, token: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM sessions WHERE token_hash = ?")).bind(token_hash(token)).execute(db.pool()).await?;
    Ok(())
}

/// The company's changes to one role's permissions (Settings › Roles).
pub async fn role_changes(db: &Db, role: Role) -> Result<Vec<(clinicflow_domain::roles::Permission, bool)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(&db.sql("SELECT permission, allowed FROM role_permissions WHERE role_key = ? AND deleted_at IS NULL"))
        .bind(role.as_str())
        .fetch_all(db.pool())
        .await?;
    Ok(rows.into_iter().filter_map(|(p, a)| clinicflow_domain::roles::Permission::parse(&p).map(|p| (p, a == 1))).collect())
}

/// Everything any of these roles may do.
pub async fn permissions_of(db: &Db, roles: &[Role]) -> Result<Vec<clinicflow_domain::roles::Permission>> {
    let mut out = Vec::new();
    for r in roles {
        for p in clinicflow_domain::roles::effective(*r, &role_changes(db, *r).await?) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    Ok(out)
}
