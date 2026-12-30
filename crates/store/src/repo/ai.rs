//! AI assistants (port step 16): one connection is one staff member. The tokens are `cf_mcp_<company>.<secret>` and
//! `cf_ref_<company>.<secret>`; only hashes are kept.

use super::auth::{new_token, token_hash};
use crate::{Db, Result, StoreError, now_ms};
use clinicflow_domain::new_id;
use serde::Serialize;

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
const CODE_FOR: i64 = 10 * MINUTE;
pub const ACCESS_SECONDS: i64 = 3600;
const REFRESH_FOR: i64 = 90 * DAY;
/// An app that lost our answer may ask again with the old token this long; later it counts as stolen.
const REUSE_GRACE: i64 = MINUTE;
const KEEP_CALLS: i64 = 90 * DAY;
const KEEP_CLIENTS: i64 = 30 * DAY;
const REPEAT: i64 = 2 * MINUTE;
/// Anyone may register an app, so a flood is refused.
const NEW_CLIENTS_AN_HOUR: i64 = 200;

pub const ACCESS: &str = "cf_mcp_";
pub const REFRESH: &str = "cf_ref_";
pub const CODE: &str = "cf_code_";

#[derive(Debug, Clone)]
pub struct Client {
    pub client_id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    secret_hash: Option<String>,
}

impl Client {
    pub fn secret_ok(&self, given: Option<&str>) -> bool {
        match &self.secret_hash {
            None => true,
            Some(h) => given.is_some_and(|g| token_hash(g) == *h),
        }
    }
}

/// The client id, and its secret when it keeps one.
pub async fn register(control: &Db, name: &str, redirect_uris: &[String], with_secret: bool) -> Result<(String, Option<String>)> {
    let now = now_ms();
    // Apps that never connected, or have not for a month.
    sqlx::query(&control.sql("DELETE FROM ai_clients WHERE COALESCE(last_used_at, created_at) < ?")).bind(now - KEEP_CLIENTS).execute(control.pool()).await?;
    let new: i64 = sqlx::query_scalar(&control.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM ai_clients WHERE created_at > ?"))
        .bind(now - 60 * MINUTE)
        .fetch_one(control.pool())
        .await?;
    if new >= NEW_CLIENTS_AN_HOUR {
        return Err(StoreError::Conflict("Too many apps are registering. Try again in an hour.".into()));
    }
    let id = format!("cfc_{}", new_token());
    let secret = with_secret.then(|| format!("cfs_{}", new_token()));
    sqlx::query(&control.sql("INSERT INTO ai_clients (client_id, name, redirect_uris, secret_hash, created_at) VALUES (?, ?, ?, ?, ?)"))
        .bind(&id)
        .bind(name)
        .bind(serde_json::to_string(redirect_uris).unwrap_or_default())
        .bind(secret.as_deref().map(token_hash))
        .bind(now)
        .execute(control.pool())
        .await?;
    Ok((id, secret))
}

pub async fn client(control: &Db, id: &str) -> Result<Client> {
    let q = control.sql("SELECT client_id, name, redirect_uris, secret_hash FROM ai_clients WHERE client_id = ?");
    let (client_id, name, uris, secret_hash): (String, String, String, Option<String>) =
        sqlx::query_as(&q).bind(id).fetch_optional(control.pool()).await?.ok_or(StoreError::NotFound)?;
    Ok(Client { client_id, name, redirect_uris: serde_json::from_str(&uris).unwrap_or_default(), secret_hash })
}

async fn used(control: &Db, client: &Client) -> Result<()> {
    sqlx::query(&control.sql("UPDATE ai_clients SET last_used_at = ? WHERE client_id = ?"))
        .bind(now_ms())
        .bind(&client.client_id)
        .execute(control.pool())
        .await?;
    Ok(())
}

/// What the person approved.
pub struct Approved<'a> {
    pub client: &'a Client,
    /// The name shown on the consent page.
    pub name: &'a str,
    pub redirect_uri: &'a str,
    pub challenge: &'a str,
    pub may_write: bool,
}

/// A code good for ten minutes, once.
pub async fn approve(db: &Db, slug: &str, user_id: &str, a: &Approved<'_>) -> Result<String> {
    let code = format!("{CODE}{slug}.{}", new_token());
    let now = now_ms();
    sqlx::query(&db.sql("DELETE FROM ai_codes WHERE expires_at < ?")).bind(now - DAY).execute(db.pool()).await?;
    let q = db.sql(
        "INSERT INTO ai_codes (code_hash, client_id, client_name, user_id, redirect_uri, challenge, may_write, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    );
    sqlx::query(&q)
        .bind(token_hash(&code))
        .bind(&a.client.client_id)
        .bind(a.name)
        .bind(user_id)
        .bind(a.redirect_uri)
        .bind(a.challenge)
        .bind(i64::from(a.may_write))
        .bind(now + CODE_FOR)
        .execute(db.pool())
        .await?;
    Ok(code)
}

pub struct Tokens {
    pub access: String,
    pub refresh: String,
    pub may_write: bool,
}

fn no(m: &str) -> StoreError {
    StoreError::Invalid(m.into())
}

/// The code and the app's proof (PKCE, already hashed) for a connection.
pub async fn exchange(control: &Db, db: &Db, slug: &str, client: &Client, code: &str, proof: &str, redirect_uri: Option<&str>) -> Result<Tokens> {
    type Row = (String, String, String, String, String, i64, i64, Option<i64>);
    let hash = token_hash(code);
    let q = db.sql("SELECT client_id, client_name, user_id, redirect_uri, challenge, may_write, expires_at, used_at FROM ai_codes WHERE code_hash = ?");
    let found: Option<Row> = sqlx::query_as(&q).bind(&hash).fetch_optional(db.pool()).await?;
    let (client_id, name, user_id, uri, challenge, may_write, until, used_at) = found.ok_or_else(|| no("Unknown authorization code"))?;
    if client_id != client.client_id {
        return Err(no("Unknown authorization code"));
    }
    let now = now_ms();
    if used_at.is_some() || until < now {
        return Err(no("The authorization code was already used or has expired"));
    }
    if redirect_uri.is_some_and(|r| r != uri) {
        return Err(no("redirect_uri does not match"));
    }
    if challenge != proof {
        return Err(no("PKCE verification failed"));
    }
    let once = sqlx::query(&db.sql("UPDATE ai_codes SET used_at = ? WHERE code_hash = ? AND used_at IS NULL")).bind(now).bind(&hash).execute(db.pool()).await?;
    if once.rows_affected() != 1 {
        return Err(no("The authorization code was already used or has expired"));
    }
    let t = Tokens { access: format!("{ACCESS}{slug}.{}", new_token()), refresh: format!("{REFRESH}{slug}.{}", new_token()), may_write: may_write == 1 };
    insert(db, &user_id, Some(&client.client_id), &name, t.may_write, &t.access, now + ACCESS_SECONDS * 1000, Some(&t.refresh)).await?;
    used(control, client).await?;
    Ok(t)
}

#[allow(clippy::too_many_arguments)]
async fn insert(db: &Db, user: &str, client: Option<&str>, name: &str, may_write: bool, access: &str, until: i64, refresh: Option<&str>) -> Result<String> {
    let (id, now) = (new_id(), now_ms());
    let q = db.sql(
        "INSERT INTO ai_connections (id, user_id, client_id, name, may_write, access_hash, access_expires_at, refresh_hash, refresh_expires_at, created_at, calls) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0)",
    );
    sqlx::query(&q)
        .bind(&id)
        .bind(user)
        .bind(client)
        .bind(name)
        .bind(i64::from(may_write))
        .bind(token_hash(access))
        .bind(until)
        .bind(refresh.map(token_hash))
        .bind(refresh.map(|_| now + REFRESH_FOR))
        .bind(now)
        .execute(db.pool())
        .await?;
    Ok(id)
}

/// Both tokens change each time. An old one used again means someone copied it: the connection ends.
pub async fn refresh(control: &Db, db: &Db, slug: &str, client: &Client, token: &str) -> Result<Tokens> {
    let (hash, now) = (token_hash(token), now_ms());
    let wrong = || no("The refresh token is invalid, expired or revoked");
    let q = db.sql(
        "SELECT c.id, c.client_id, c.may_write, c.user_id FROM ai_connections c WHERE c.refresh_hash = ? AND c.ended_at IS NULL AND c.refresh_expires_at > ?",
    );
    let found: Option<(String, Option<String>, i64, String)> = sqlx::query_as(&q).bind(&hash).bind(now).fetch_optional(db.pool()).await?;
    let Some((id, owner, may_write, user)) = found else {
        let q = db.sql("UPDATE ai_connections SET ended_at = ? WHERE previous_refresh_hash = ? AND client_id = ? AND ended_at IS NULL AND refreshed_at < ?");
        let ended = sqlx::query(&q).bind(now).bind(&hash).bind(&client.client_id).bind(now - REUSE_GRACE).execute(db.pool()).await?;
        if ended.rows_affected() > 0 {
            tracing::warn!(company = slug, "an assistant's old refresh token was used again: connection ended");
        }
        return Err(wrong());
    };
    if owner.as_deref() != Some(&client.client_id) || !may_connect(db, &user).await? {
        return Err(wrong());
    }
    let t = Tokens { access: format!("{ACCESS}{slug}.{}", new_token()), refresh: format!("{REFRESH}{slug}.{}", new_token()), may_write: may_write == 1 };
    let q = db.sql(
        "UPDATE ai_connections SET access_hash = ?, access_expires_at = ?, previous_refresh_hash = refresh_hash, refresh_hash = ?, refresh_expires_at = ?, refreshed_at = ? \
         WHERE id = ? AND refresh_hash = ?",
    );
    let done = sqlx::query(&q)
        .bind(token_hash(&t.access))
        .bind(now + ACCESS_SECONDS * 1000)
        .bind(token_hash(&t.refresh))
        .bind(now + REFRESH_FOR)
        .bind(now)
        .bind(&id)
        .bind(&hash)
        .execute(db.pool())
        .await?;
    if done.rows_affected() != 1 {
        return Err(wrong());
    }
    used(control, client).await?;
    Ok(t)
}

/// The person still works here and their role still allows it.
async fn may_connect(db: &Db, user_id: &str) -> Result<bool> {
    let q = db.sql("SELECT id FROM users WHERE id = ? AND status = 'active' AND can_sign_in = 1 AND deleted_at IS NULL");
    let there: Option<String> = sqlx::query_scalar(&q).bind(user_id).fetch_optional(db.pool()).await?;
    Ok(there.is_some() && super::auth::user_by_id(db, user_id).await?.may(clinicflow_domain::roles::Permission::AiConnect))
}

/// Ends the connection an access or refresh token belongs to.
pub async fn revoke(db: &Db, token: &str) -> Result<()> {
    let hash = token_hash(token);
    sqlx::query(&db.sql("UPDATE ai_connections SET ended_at = ? WHERE (access_hash = ? OR refresh_hash = ?) AND ended_at IS NULL"))
        .bind(now_ms())
        .bind(&hash)
        .bind(&hash)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// For an assistant that cannot sign in by itself: a token shown once.
pub async fn personal(db: &Db, slug: &str, user_id: &str, name: &str, days: i64, may_write: bool) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(no("Write which assistant it is for"));
    }
    if ![30, 90, 180, 365].contains(&days) {
        return Err(no("Choose how long it works"));
    }
    let token = format!("{ACCESS}{slug}.{}", new_token());
    insert(db, user_id, None, name, may_write, &token, now_ms() + days * DAY, None).await?;
    Ok(token)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Live {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub may_write: i64,
}

/// The connection and its user for an access token.
pub async fn by_token(db: &Db, token: &str) -> Result<(Live, super::auth::User)> {
    let q = db.sql("SELECT id, user_id, name, may_write FROM ai_connections WHERE access_hash = ? AND access_expires_at > ? AND ended_at IS NULL");
    let c: Live = sqlx::query_as(&q).bind(token_hash(token)).bind(now_ms()).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    if !may_connect(db, &c.user_id).await? {
        return Err(StoreError::NotFound);
    }
    let u = super::auth::user_by_id(db, &c.user_id).await?;
    Ok((c, u))
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Connection {
    pub id: String,
    pub user_id: String,
    pub user_name: String,
    pub name: String,
    pub personal: i64,
    pub may_write: i64,
    pub until: i64,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub calls: i64,
    pub ended_at: Option<i64>,
}

/// One person's connections, or everyone's; those that ended stay listed for 90 days.
pub async fn list(db: &Db, user_id: Option<&str>) -> Result<Vec<Connection>> {
    let old = now_ms() - KEEP_CALLS;
    sqlx::query(&db.sql("DELETE FROM ai_calls WHERE created_at < ?")).bind(old).execute(db.pool()).await?;
    sqlx::query(&db.sql("DELETE FROM ai_connections WHERE COALESCE(ended_at, refresh_expires_at, access_expires_at) < ?")).bind(old).execute(db.pool()).await?;
    let q = db.sql(
        "SELECT c.id, c.user_id, u.name AS user_name, c.name, CASE WHEN c.client_id IS NULL THEN CAST(1 AS BIGINT) ELSE CAST(0 AS BIGINT) END AS personal, c.may_write, \
         COALESCE(c.refresh_expires_at, c.access_expires_at) AS until, c.created_at, c.last_used_at, c.calls, c.ended_at \
         FROM ai_connections c JOIN users u ON u.id = c.user_id WHERE (? = '' OR c.user_id = ?) ORDER BY CASE WHEN c.ended_at IS NULL THEN 0 ELSE 1 END, c.created_at DESC",
    );
    let user = user_id.unwrap_or_default();
    Ok(sqlx::query_as(&q).bind(user).bind(user).fetch_all(db.pool()).await?)
}

/// `user_id`: only their own.
pub async fn stop(db: &Db, id: &str, user_id: Option<&str>) -> Result<()> {
    let user = user_id.unwrap_or_default();
    let q = db.sql("UPDATE ai_connections SET ended_at = ? WHERE id = ? AND (? = '' OR user_id = ?) AND ended_at IS NULL");
    let n = sqlx::query(&q).bind(now_ms()).bind(id).bind(user).bind(user).execute(db.pool()).await?.rows_affected();
    if n == 1 { Ok(()) } else { Err(StoreError::NotFound) }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Call {
    pub tool: String,
    pub status: i64,
    pub error: Option<String>,
    pub created_at: i64,
}

pub async fn calls(db: &Db, id: &str, user_id: Option<&str>) -> Result<Vec<Call>> {
    let user = user_id.unwrap_or_default();
    let q = db.sql(
        "SELECT k.tool, k.status, k.error, k.created_at FROM ai_calls k JOIN ai_connections c ON c.id = k.connection_id \
         WHERE c.id = ? AND (? = '' OR c.user_id = ?) ORDER BY k.created_at DESC, k.id DESC LIMIT 50",
    );
    Ok(sqlx::query_as(&q).bind(id).bind(user).bind(user).fetch_all(db.pool()).await?)
}

/// The same change by the same connection in the last two minutes: most likely a retry, and money must not count twice.
pub async fn just_done(db: &Db, id: &str, change: &str) -> Result<bool> {
    let q = db.sql("SELECT id FROM ai_calls WHERE connection_id = ? AND change_hash = ? AND status < 300 AND created_at > ? LIMIT 1");
    let found: Option<String> = sqlx::query_scalar(&q).bind(id).bind(change).bind(now_ms() - REPEAT).fetch_optional(db.pool()).await?;
    Ok(found.is_some())
}

pub struct Done<'a> {
    pub tool: &'a str,
    pub path: Option<&'a str>,
    pub status: i64,
    pub error: Option<&'a str>,
    pub change: Option<&'a str>,
    pub took_ms: i64,
}

pub async fn note(db: &Db, id: &str, d: &Done<'_>) -> Result<()> {
    let now = now_ms();
    let q = db.sql("INSERT INTO ai_calls (id, connection_id, tool, path, status, error, change_hash, took_ms, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)");
    sqlx::query(&q)
        .bind(new_id())
        .bind(id)
        .bind(d.tool)
        .bind(d.path)
        .bind(d.status)
        .bind(d.error.map(|e| e.chars().take(200).collect::<String>()))
        .bind(d.change)
        .bind(d.took_ms)
        .bind(now)
        .execute(db.pool())
        .await?;
    sqlx::query(&db.sql("UPDATE ai_connections SET calls = calls + 1, last_used_at = ? WHERE id = ?")).bind(now).bind(id).execute(db.pool()).await?;
    Ok(())
}
