//! Staff accounts and sign-in sessions. Passwords: Argon2id. Session tokens: random, stored only as a SHA-256 hash.

use crate::{Db, Result, StoreError, Tx, now_ms};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use clinicflow_domain::roles::Role;
use rand::RngCore;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

pub const SESSION_MS: i64 = 12 * 3600 * 1000;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: String,
    pub clinic_id: Option<String>,
}

impl User {
    pub fn role(&self) -> Role {
        Role::parse(&self.role).unwrap_or(Role::Nurse)
    }
}

pub fn hash_password(pw: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default().hash_password(pw.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| StoreError::Invalid(e.to_string()))
}

fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub async fn create_user(tx: &mut Tx, email: &str, name: &str, role: Role, password: &str, clinic_id: Option<&str>) -> Result<String> {
    if password.len() < 8 {
        return Err(StoreError::Invalid("Password must be at least 8 characters".into()));
    }
    let id = clinicflow_domain::new_id();
    let hash = hash_password(password)?;
    let q = tx.sql("INSERT INTO users (id, email, name, role, password_hash, clinic_id, active, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 1, 1, ?, ?)");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(email.to_lowercase())
        .bind(name)
        .bind(role.as_str())
        .bind(hash)
        .bind(clinic_id)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("users", &id, "insert", &json!({"email": email, "name": name, "role": role.as_str()})).await?;
    Ok(id)
}

/// Check the password and open a session. Returns the raw token (shown once) and the user.
/// The same error for a wrong email and a wrong password, so accounts cannot be guessed.
pub async fn login(db: &Db, email: &str, password: &str, device_id: &str) -> Result<(String, User)> {
    let row: Option<(String, String)> = sqlx::query_as(&db.sql("SELECT id, password_hash FROM users WHERE email = ? AND active = 1 AND deleted_at IS NULL"))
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
    let user = user_by_id(db, &id).await?;
    Ok((token, user))
}

pub async fn user_by_token(db: &Db, token: &str) -> Result<User> {
    sqlx::query_as(&db.sql("SELECT u.id, u.email, u.name, u.role, u.clinic_id FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ? AND s.expires_at > ? AND u.active = 1"))
        .bind(token_hash(token))
        .bind(now_ms())
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)
}

pub async fn user_by_id(db: &Db, id: &str) -> Result<User> {
    sqlx::query_as(&db.sql("SELECT id, email, name, role, clinic_id FROM users WHERE id = ?"))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)
}

pub async fn logout(db: &Db, token: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM sessions WHERE token_hash = ?")).bind(token_hash(token)).execute(db.pool()).await?;
    Ok(())
}
