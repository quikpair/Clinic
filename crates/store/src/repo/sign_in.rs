//! Signing in safely (port step 1b, mock-up docs/mockups/my-account.html): wrong passwords slow down, a second step with
//! an authenticator app (RFC 6238), a new password by email, one's own password and the devices one is signed in on.

use super::auth::{User, check_password, hash_password, new_token, open_session, token_hash, verify_password};
use crate::{Db, Result, Sealer, StoreError, now_ms};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::Serialize;
use serde_json::json;
use sha1::Sha1;

const MINUTE: i64 = 60_000;
/// Wrong passwords for one email from one address, before waiting; and for one email from anywhere.
const TRIES_HERE: (i64, i64) = (5, 5 * MINUTE);
const TRIES_ANYWHERE: (i64, i64) = (50, 60 * MINUTE);
const CODE_TRIES: i64 = 5;
pub(crate) const TWO_STEP_FOR: i64 = 5 * MINUTE;
const RESET_FOR: i64 = 60 * MINUTE;
const RECOVERY_CODES: usize = 8;

pub enum SignedIn {
    Yes(Box<(String, User)>),
    /// The password was right; the code from the authenticator app is still needed.
    Code(String),
}

fn wait() -> StoreError {
    StoreError::Conflict("Too many wrong tries. Wait 5 minutes and try again.".into())
}

async fn failures(db: &Db, who: &str, since: i64) -> Result<i64> {
    let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM sign_in_failures WHERE who = ? AND at > ?");
    Ok(sqlx::query_scalar(&q).bind(who).bind(since).fetch_one(db.pool()).await?)
}

/// The keys tries are counted under. Hashed: the list says nothing about who tried.
fn keys(email: &str, from: &str) -> [(String, (i64, i64)); 2] {
    let e = email.trim().to_lowercase();
    [(token_hash(&format!("{e}|{from}")), TRIES_HERE), (token_hash(&e), TRIES_ANYWHERE)]
}

async fn failed(db: &Db, email: &str, from: &str) -> Result<()> {
    let now = now_ms();
    for (who, _) in keys(email, from) {
        let q = db.sql("INSERT INTO sign_in_failures (id, who, at) VALUES (?, ?, ?)");
        sqlx::query(&q).bind(clinicflow_domain::new_id()).bind(who).bind(now).execute(db.pool()).await?;
    }
    sqlx::query(&db.sql("DELETE FROM sign_in_failures WHERE at < ?")).bind(now - 24 * 60 * MINUTE).execute(db.pool()).await?;
    Ok(())
}

/// `from`: the address the request came from, `device`: what to call it in the list of devices.
pub async fn sign_in(db: &Db, email: &str, password: &str, from: &str, device_id: &str, device: &str) -> Result<SignedIn> {
    let now = now_ms();
    for (who, (most, within)) in keys(email, from) {
        if failures(db, &who, now - within).await? >= most {
            return Err(wait());
        }
    }
    let id = match check_password(db, email, password).await {
        Ok(id) => id,
        Err(e) => {
            failed(db, email, from).await?;
            return Err(e);
        }
    };
    if two_step_on(db, &id).await? {
        return Ok(SignedIn::Code(ticket(db, "two_step", &id, TWO_STEP_FOR).await?));
    }
    let [(here, _), _] = keys(email, from);
    sqlx::query(&db.sql("DELETE FROM sign_in_failures WHERE who = ?")).bind(here).execute(db.pool()).await?;
    Ok(SignedIn::Yes(Box::new(open_session(db, &id, device_id, Some(device)).await?)))
}

pub(crate) async fn ticket(db: &Db, kind: &str, user_id: &str, lasts: i64) -> Result<String> {
    let (token, now) = (new_token(), now_ms());
    sqlx::query(&db.sql("DELETE FROM sign_in_tickets WHERE expires_at < ?")).bind(now).execute(db.pool()).await?;
    let q = db.sql("INSERT INTO sign_in_tickets (token_hash, kind, user_id, created_at, expires_at, tries) VALUES (?, ?, ?, ?, ?, 0)");
    sqlx::query(&q).bind(token_hash(&token)).bind(kind).bind(user_id).bind(now).bind(now + lasts).execute(db.pool()).await?;
    Ok(token)
}

async fn ticket_user(db: &Db, kind: &str, token: &str) -> Result<Option<String>> {
    let q = db.sql(
        "SELECT t.user_id FROM sign_in_tickets t JOIN users u ON u.id = t.user_id \
         WHERE t.token_hash = ? AND t.kind = ? AND t.expires_at > ? AND t.tries < ? AND u.status = 'active' AND u.can_sign_in = 1 AND u.deleted_at IS NULL",
    );
    Ok(sqlx::query_scalar(&q).bind(token_hash(token)).bind(kind).bind(now_ms()).bind(CODE_TRIES).fetch_optional(db.pool()).await?)
}

/// Use a ticket up. Only one caller gets `true`.
async fn spend(db: &Db, token: &str) -> Result<bool> {
    Ok(sqlx::query(&db.sql("DELETE FROM sign_in_tickets WHERE token_hash = ?")).bind(token_hash(token)).execute(db.pool()).await?.rows_affected() == 1)
}

// ---------------------------------------------------------------- the second step

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32(b: &[u8]) -> String {
    let (mut out, mut acc, mut bits) = (String::new(), 0u32, 0);
    for x in b {
        acc = (acc << 8) | u32::from(*x);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn code_at(secret: &[u8], step: i64) -> String {
    let mut m = <Hmac<Sha1> as Mac>::new_from_slice(secret).expect("any length works");
    m.update(&step.to_be_bytes());
    let h = m.finalize().into_bytes();
    let at = usize::from(h[19] & 15);
    let n = u32::from_be_bytes([h[at] & 0x7f, h[at + 1], h[at + 2], h[at + 3]]);
    format!("{:06}", n % 1_000_000)
}

/// The 30 seconds this code belongs to: now, or just before or after (phones' clocks differ a little).
fn step_of(secret: &[u8], code: &str, now: i64) -> Option<i64> {
    let s = now / 30_000;
    [s, s - 1, s + 1].into_iter().find(|s| code_at(secret, *s) == code)
}

#[derive(sqlx::FromRow)]
struct Step {
    secret_sealed: String,
    confirmed_at: Option<i64>,
    recovery: String,
}

async fn row(db: &Db, user_id: &str) -> Result<Option<Step>> {
    let q = db.sql("SELECT secret_sealed, confirmed_at, recovery FROM two_step WHERE user_id = ?");
    Ok(sqlx::query_as(&q).bind(user_id).fetch_optional(db.pool()).await?)
}

pub async fn two_step_on(db: &Db, user_id: &str) -> Result<bool> {
    Ok(row(db, user_id).await?.is_some_and(|r| r.confirmed_at.is_some()))
}

fn secret(sealer: &Sealer, r: &Step) -> Result<Vec<u8>> {
    hex::decode(sealer.open(&r.secret_sealed)?).map_err(|e| StoreError::Seal(e.to_string()))
}

/// Is this a good code? Each works once, whoever is first.
async fn code_ok(db: &Db, sealer: &Sealer, user_id: &str, code: &str) -> Result<bool> {
    let Some(r) = row(db, user_id).await? else { return Ok(false) };
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    if let Some(step) = step_of(&secret(sealer, &r)?, &code, now_ms()) {
        let q = db.sql("UPDATE two_step SET last_step = ? WHERE user_id = ? AND last_step < ?");
        return Ok(sqlx::query(&q).bind(step).bind(user_id).bind(step).execute(db.pool()).await?.rows_affected() == 1);
    }
    let mut left: Vec<String> = serde_json::from_str(&r.recovery).unwrap_or_default();
    let Some(at) = left.iter().position(|h| *h == token_hash(&code)) else { return Ok(false) };
    left.remove(at);
    let q = db.sql("UPDATE two_step SET recovery = ? WHERE user_id = ? AND recovery = ?");
    Ok(sqlx::query(&q).bind(json!(left).to_string()).bind(user_id).bind(&r.recovery).execute(db.pool()).await?.rows_affected() == 1)
}

/// The code after the password.
pub async fn finish(db: &Db, sealer: &Sealer, ticket: &str, code: &str, device_id: &str, device: &str) -> Result<(String, User)> {
    let user_id = ticket_user(db, "two_step", ticket).await?.ok_or_else(gone)?;
    pass(db, sealer, ticket, &user_id, code).await?;
    open_session(db, &user_id, device_id, Some(device)).await
}

pub(crate) fn gone() -> StoreError {
    StoreError::Conflict("That took too long, or too many wrong codes. Sign in again.".into())
}

/// Check the code for this ticket and use the ticket up. Staff and super admins (whose ids are in the control database).
pub(crate) async fn pass(db: &Db, sealer: &Sealer, ticket: &str, user_id: &str, code: &str) -> Result<()> {
    // Counted before it is checked, so many tries at once do not get through.
    let q = db.sql("UPDATE sign_in_tickets SET tries = tries + 1 WHERE token_hash = ? AND tries < ?");
    if sqlx::query(&q).bind(token_hash(ticket)).bind(CODE_TRIES).execute(db.pool()).await?.rows_affected() == 0 {
        return Err(gone());
    }
    // The password was right, but codes must not be guessed by signing in again and again either.
    let who = token_hash(&format!("code|{user_id}"));
    if failures(db, &who, now_ms() - 15 * MINUTE).await? >= 15 {
        return Err(wait());
    }
    if !code_ok(db, sealer, user_id, code).await? {
        let q = db.sql("INSERT INTO sign_in_failures (id, who, at) VALUES (?, ?, ?)");
        sqlx::query(&q).bind(clinicflow_domain::new_id()).bind(who).bind(now_ms()).execute(db.pool()).await?;
        return Err(StoreError::Invalid("Wrong code. Enter the newest one from the app.".into()));
    }
    if !spend(db, ticket).await? {
        return Err(gone());
    }
    Ok(())
}

async fn password_ok(db: &Db, user_id: &str, password: &str) -> Result<()> {
    let hash: String = sqlx::query_scalar(&db.sql("SELECT password_hash FROM users WHERE id = ?")).bind(user_id).fetch_one(db.pool()).await?;
    own_password(db, user_id, password, &hash).await
}

/// One's own password, asked again by someone already signed in. Wrong ones are counted.
pub(crate) async fn own_password(db: &Db, user_id: &str, password: &str, hash: &str) -> Result<()> {
    let who = token_hash(&format!("own|{user_id}"));
    if failures(db, &who, now_ms() - TRIES_HERE.1).await? >= TRIES_HERE.0 {
        return Err(wait());
    }
    if verify_password(password, hash) {
        return Ok(());
    }
    let q = db.sql("INSERT INTO sign_in_failures (id, who, at) VALUES (?, ?, ?)");
    sqlx::query(&q).bind(clinicflow_domain::new_id()).bind(who).bind(now_ms()).execute(db.pool()).await?;
    Err(StoreError::Invalid("Your password is not right".into()))
}

#[derive(Debug, Serialize)]
pub struct Setup {
    /// To type into the app when the QR cannot be scanned.
    pub key: String,
    pub link: String,
}

/// Start: a new secret for the authenticator app. It counts only once a first code was entered.
pub async fn start(db: &Db, sealer: &Sealer, user: &User, password: &str) -> Result<Setup> {
    password_ok(db, &user.id, password).await?;
    begin(db, sealer, &user.id, &user.email).await
}

pub(crate) async fn begin(db: &Db, sealer: &Sealer, user_id: &str, email: &str) -> Result<Setup> {
    if two_step_on(db, user_id).await? {
        return Err(StoreError::Conflict("Two-step sign-in is already on".into()));
    }
    let mut raw = [0u8; 20];
    rand::thread_rng().fill_bytes(&mut raw);
    let q = db.sql(
        "INSERT INTO two_step (user_id, secret_sealed, confirmed_at, last_step, recovery) VALUES (?, ?, NULL, 0, '[]') \
         ON CONFLICT (user_id) DO UPDATE SET secret_sealed = excluded.secret_sealed, last_step = 0, recovery = '[]' WHERE two_step.confirmed_at IS NULL",
    );
    sqlx::query(&q).bind(user_id).bind(sealer.seal(&hex::encode(raw))?).execute(db.pool()).await?;
    let key = base32(&raw);
    let name: String =
        email.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    Ok(Setup { link: format!("otpauth://totp/ClinicFlow:{name}?secret={key}&issuer=ClinicFlow"), key })
}

/// The first code was right: on from now, with codes for a lost phone (shown once).
pub async fn confirm(db: &Db, sealer: &Sealer, user_id: &str, code: &str) -> Result<Vec<String>> {
    let (codes, hashes) = first_code(db, sealer, user_id, code).await?;
    let mut tx = db.begin().await?;
    sqlx::query(&tx.sql(CONFIRM)).bind(now_ms()).bind(hashes).bind(user_id).execute(&mut *tx.tx).await?;
    tx.log("users", user_id, "update", &json!({"two_step": "on"})).await?;
    tx.commit().await?;
    Ok(codes)
}

pub(crate) const CONFIRM: &str = "UPDATE two_step SET confirmed_at = ?, recovery = ? WHERE user_id = ?";

/// Check the first code and make the codes for a lost phone: to show, and hashed (JSON) to keep.
pub(crate) async fn first_code(db: &Db, sealer: &Sealer, user_id: &str, code: &str) -> Result<(Vec<String>, String)> {
    match row(db, user_id).await? {
        Some(r) if r.confirmed_at.is_none() => {}
        _ => return Err(StoreError::Conflict("Start again".into())),
    }
    if !code_ok(db, sealer, user_id, code).await? {
        return Err(StoreError::Invalid("Wrong code. Enter the newest one from the app.".into()));
    }
    let codes: Vec<String> = (0..RECOVERY_CODES)
        .map(|_| {
            let mut b = [0u8; 5];
            rand::thread_rng().fill_bytes(&mut b);
            let h = hex::encode(b);
            format!("{}-{}", &h[..5], &h[5..])
        })
        .collect();
    let hashes: Vec<String> = codes.iter().map(|c| token_hash(&c.replace('-', ""))).collect();
    Ok((codes, json!(hashes).to_string()))
}

pub async fn turn_off(db: &Db, user_id: &str, password: &str) -> Result<()> {
    password_ok(db, user_id, password).await?;
    remove(db, user_id).await
}

/// Off without the phone or the password: an administrator, for someone who lost their phone.
pub async fn remove(db: &Db, user_id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(&tx.sql("DELETE FROM two_step WHERE user_id = ?")).bind(user_id).execute(&mut *tx.tx).await?;
    tx.log("users", user_id, "update", &json!({"two_step": "off"})).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- passwords

async fn set_password(db: &Db, user_id: &str, password: &str, keep: Option<&str>) -> Result<()> {
    if password.chars().count() < 8 {
        return Err(StoreError::Invalid("Password must be at least 8 characters".into()));
    }
    let hash = hash_password(password)?;
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql("UPDATE users SET password_hash = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(hash)
        .bind(hlc)
        .bind(dev)
        .bind(user_id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("users", user_id, "update", &json!({"password": "changed"})).await?;
    // Whoever knew the old password is out.
    sqlx::query(&tx.sql("DELETE FROM sessions WHERE user_id = ? AND token_hash <> ?"))
        .bind(user_id)
        .bind(keep.map(token_hash).unwrap_or_default())
        .execute(&mut *tx.tx)
        .await?;
    sqlx::query(&tx.sql("DELETE FROM sign_in_tickets WHERE user_id = ?")).bind(user_id).execute(&mut *tx.tx).await?;
    tx.commit().await
}

/// One's own new password: signed out everywhere else.
pub async fn change_password(db: &Db, user_id: &str, old: &str, new: &str, token: &str) -> Result<()> {
    password_ok(db, user_id, old).await?;
    if old == new {
        return Err(StoreError::Invalid("Choose a password you have not used".into()));
    }
    set_password(db, user_id, new, Some(token)).await
}

/// A forgotten password: (name, address, code for the link), or None when nobody signs in with this email or a link
/// went out a minute ago. The person asking is told the same either way.
pub async fn forgot(db: &Db, email: &str) -> Result<Option<(String, String, String)>> {
    let q = db.sql("SELECT id, name, email FROM users WHERE email = ? AND status = 'active' AND can_sign_in = 1 AND deleted_at IS NULL");
    let found: Option<(String, String, String)> = sqlx::query_as(&q).bind(email.trim().to_lowercase()).fetch_optional(db.pool()).await?;
    let Some((id, name, to)) = found else { return Ok(None) };
    let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM sign_in_tickets WHERE user_id = ? AND kind = 'reset' AND created_at > ?");
    let just: i64 = sqlx::query_scalar(&q).bind(&id).bind(now_ms() - MINUTE).fetch_one(db.pool()).await?;
    if just > 0 {
        return Ok(None);
    }
    Ok(Some((name, to, ticket(db, "reset", &id, RESET_FOR).await?)))
}

pub async fn reset(db: &Db, code: &str, password: &str) -> Result<()> {
    let gone = || StoreError::Conflict("This link was used or is older than an hour. Ask for a new one.".into());
    let user = ticket_user(db, "reset", code).await?.ok_or_else(gone)?;
    if password.chars().count() < 8 {
        return Err(StoreError::Invalid("Password must be at least 8 characters".into()));
    }
    if !spend(db, code).await? {
        return Err(gone());
    }
    set_password(db, &user, password, None).await
}

// ---------------------------------------------------------------- devices

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Device {
    /// The start of the stored hash: names the row, opens nothing.
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    #[sqlx(skip)]
    pub this: bool,
}

pub async fn devices(db: &Db, user_id: &str, token: &str) -> Result<Vec<Device>> {
    let q = db.sql(
        "SELECT token_hash AS id, COALESCE(device_name, 'Unknown device') AS name, created_at, COALESCE(last_seen_at, created_at) AS last_seen_at \
         FROM sessions WHERE user_id = ? AND expires_at > ? ORDER BY COALESCE(last_seen_at, created_at) DESC",
    );
    let mut v: Vec<Device> = sqlx::query_as(&q).bind(user_id).bind(now_ms()).fetch_all(db.pool()).await?;
    let mine = token_hash(token);
    for d in &mut v {
        d.this = d.id == mine;
        d.id.truncate(16);
    }
    Ok(v)
}

/// Sign out one device, or (`None`) every other one.
pub async fn sign_out(db: &Db, user_id: &str, token: &str, device: Option<&str>) -> Result<()> {
    let mine = token_hash(token);
    match device {
        Some(id) => {
            let q = db.sql("DELETE FROM sessions WHERE user_id = ? AND substr(token_hash, 1, 16) = ?");
            sqlx::query(&q).bind(user_id).bind(id).execute(db.pool()).await?;
        }
        None => {
            sqlx::query(&db.sql("DELETE FROM sessions WHERE user_id = ? AND token_hash <> ?")).bind(user_id).bind(mine).execute(db.pool()).await?;
        }
    }
    Ok(())
}

/// For tests: the code the app would show now.
#[doc(hidden)]
pub async fn code_now(db: &Db, sealer: &Sealer, user_id: &str, later: i64) -> Result<String> {
    let r = row(db, user_id).await?.ok_or(StoreError::NotFound)?;
    Ok(code_at(&secret(sealer, &r)?, now_ms() / 30_000 + later))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_standard() {
        // RFC 6238 appendix B (SHA-1), last six digits.
        let s = b"12345678901234567890";
        for (at, code) in [(59, "287082"), (1111111109, "081804"), (1234567890, "005924"), (20000000000, "353130")] {
            assert_eq!(code_at(s, at / 30), code);
            assert_eq!(step_of(s, code, at * 1000), Some(at / 30));
        }
        assert_eq!(base32(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32(b"fo"), "MZXQ");
    }
}
