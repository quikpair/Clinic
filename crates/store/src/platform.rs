//! Super admin (doc 18): super admin logins, creating companies with their data in the common database or in their
//! own database, checking a supplied database, and moving a company out of the common database.
//! Everything here works on the control database; company data is reached through [`Tenants`].

use crate::repo::auth::{hash_password, token_hash, verify_password};
use crate::repo::setup::{self, Company};
use crate::repo::sign_in;
use crate::tenants::{TENANT_COLS, Tenant, Tenants, postgres_database_url};
use crate::{Backend, Db, Result, Sealer, StoreError, now_ms, valid_schema};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sqlx::{Executor, Row};
use std::time::Duration;

pub const SESSION_MS: i64 = 8 * 3600 * 1000;
/// Account names that are not companies.
const RESERVED: &[&str] = &["platform", "admin", "api", "www", "app", "static", "superadmin", "node"];

// ---------- super admin logins ----------

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Admin {
    pub id: String,
    pub email: String,
    pub name: String,
}

/// Create the first super admin (from `SUPER_ADMIN_EMAIL` / `SUPER_ADMIN_PASSWORD`) when there is none yet.
pub async fn ensure_first_admin(control: &Db, email: &str, name: &str, password: &str) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM platform_admins").fetch_one(control.pool()).await?;
    if n > 0 {
        return Ok(false);
    }
    add_admin(control, email, name, password).await?;
    Ok(true)
}

pub async fn add_admin(control: &Db, email: &str, name: &str, password: &str) -> Result<String> {
    if password.chars().count() < 10 {
        return Err(StoreError::Invalid("Super admin passwords need at least 10 characters".into()));
    }
    let email = email.trim();
    if !email.contains('@') || email.contains(' ') || name.trim().is_empty() {
        return Err(StoreError::Invalid("Give a name and an email".into()));
    }
    let q = control.sql("SELECT COUNT(*) FROM platform_admins WHERE email = ?");
    let taken: i64 = sqlx::query_scalar(&q).bind(email.to_lowercase()).fetch_one(control.pool()).await?;
    if taken > 0 {
        return Err(StoreError::Conflict("This email is already a super admin".into()));
    }
    let id = clinicflow_domain::new_id();
    sqlx::query(&control.sql("INSERT INTO platform_admins (id, email, name, password_hash, status, created_at) VALUES (?, ?, ?, ?, 'active', ?)"))
        .bind(&id)
        .bind(email.trim().to_lowercase())
        .bind(name)
        .bind(hash_password(password)?)
        .bind(now_ms())
        .execute(control.pool())
        .await?;
    Ok(id)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AdminRow {
    pub id: String,
    pub email: String,
    pub name: String,
    /// active | off
    pub status: String,
    pub last_login_at: Option<i64>,
    /// 1: a code from their phone is asked after the password.
    pub two_step: i64,
}

pub async fn admins(control: &Db) -> Result<Vec<AdminRow>> {
    let q = "SELECT a.id, a.email, a.name, a.status, a.last_login_at, \
             CAST((SELECT COUNT(*) FROM two_step t WHERE t.user_id = a.id AND t.confirmed_at IS NOT NULL) AS BIGINT) AS two_step \
             FROM platform_admins a ORDER BY a.created_at";
    Ok(sqlx::query_as(q).fetch_all(control.pool()).await?)
}

/// Switch a super admin off (signed out at once) or on again. Nobody switches themselves off, so one always stays.
pub async fn switch_admin(control: &Db, me: &str, id: &str, on: bool) -> Result<()> {
    if me == id {
        return Err(StoreError::Conflict("You cannot switch yourself off".into()));
    }
    let q = control.sql("UPDATE platform_admins SET status = ? WHERE id = ?");
    if sqlx::query(&q).bind(if on { "active" } else { "off" }).bind(id).execute(control.pool()).await?.rows_affected() == 0 {
        return Err(StoreError::NotFound);
    }
    if !on {
        sqlx::query(&control.sql("DELETE FROM platform_sessions WHERE admin_id = ?")).bind(id).execute(control.pool()).await?;
    }
    audit(control, Some(me), if on { "admin.on" } else { "admin.off" }, None, &admin_by_id(control, id).await?.name).await
}

/// Change one's own password; every other sign-in of this person ends.
pub async fn change_password(control: &Db, me: &str, token: &str, old: &str, new: &str) -> Result<()> {
    let q = control.sql("SELECT password_hash FROM platform_admins WHERE id = ?");
    let hash: String = sqlx::query_scalar(&q).bind(me).fetch_optional(control.pool()).await?.ok_or(StoreError::NotFound)?;
    if !verify_password(old, &hash) {
        return Err(StoreError::Invalid("The present password is wrong".into()));
    }
    if new.chars().count() < 10 {
        return Err(StoreError::Invalid("Super admin passwords need at least 10 characters".into()));
    }
    let q = control.sql("UPDATE platform_admins SET password_hash = ? WHERE id = ?");
    sqlx::query(&q).bind(hash_password(new)?).bind(me).execute(control.pool()).await?;
    let q = control.sql("DELETE FROM platform_sessions WHERE admin_id = ? AND token_hash <> ?");
    sqlx::query(&q).bind(me).bind(token_hash(token)).execute(control.pool()).await?;
    sqlx::query(&control.sql("DELETE FROM sign_in_tickets WHERE user_id = ?")).bind(me).execute(control.pool()).await?;
    audit(control, Some(me), "admin.password", None, "").await
}

pub enum SignedIn {
    Yes(String, Admin),
    /// The password was right; the code from the authenticator app is still needed.
    Code(String),
}

/// Check the password. The same error for a wrong email and a wrong password.
pub async fn login(control: &Db, email: &str, password: &str) -> Result<SignedIn> {
    let row: Option<(String, String)> = sqlx::query_as(&control.sql("SELECT id, password_hash FROM platform_admins WHERE email = ? AND status = 'active'"))
        .bind(email.trim().to_lowercase())
        .fetch_optional(control.pool())
        .await?;
    let wrong = || StoreError::Invalid("Wrong email or password".into());
    let id = match row {
        Some((id, hash)) if verify_password(password, &hash) => id,
        Some(_) => return Err(wrong()),
        None => {
            let _ = verify_password(password, "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
            return Err(wrong());
        }
    };
    if sign_in::two_step_on(control, &id).await? {
        return Ok(SignedIn::Code(sign_in::ticket(control, "super_admin", &id, sign_in::TWO_STEP_FOR).await?));
    }
    let (token, admin) = open_session(control, &id).await?;
    Ok(SignedIn::Yes(token, admin))
}

/// The code after the password.
pub async fn login_code(control: &Db, sealer: &Sealer, ticket: &str, code: &str) -> Result<(String, Admin)> {
    let q = control.sql(
        "SELECT a.id FROM sign_in_tickets t JOIN platform_admins a ON a.id = t.user_id \
         WHERE t.token_hash = ? AND t.kind = 'super_admin' AND t.expires_at > ? AND a.status = 'active'",
    );
    let id: Option<String> = sqlx::query_scalar(&q).bind(token_hash(ticket)).bind(now_ms()).fetch_optional(control.pool()).await?;
    let id = id.ok_or_else(sign_in::gone)?;
    sign_in::pass(control, sealer, ticket, &id, code).await?;
    open_session(control, &id).await
}

async fn my_password(control: &Db, me: &str, password: &str) -> Result<()> {
    let q = control.sql("SELECT password_hash FROM platform_admins WHERE id = ?");
    let hash: String = sqlx::query_scalar(&q).bind(me).fetch_optional(control.pool()).await?.ok_or(StoreError::NotFound)?;
    sign_in::own_password(control, me, password, &hash).await
}

/// A new secret for the authenticator app. It counts only once a first code was entered.
pub async fn two_step_start(control: &Db, sealer: &Sealer, me: &Admin, password: &str) -> Result<sign_in::Setup> {
    my_password(control, &me.id, password).await?;
    sign_in::begin(control, sealer, &me.id, &me.email).await
}

/// The first code was right: on from now. Returns the codes for a lost phone, shown once.
pub async fn two_step_confirm(control: &Db, sealer: &Sealer, me: &str, code: &str) -> Result<Vec<String>> {
    let (codes, hashes) = sign_in::first_code(control, sealer, me, code).await?;
    sqlx::query(&control.sql(sign_in::CONFIRM)).bind(now_ms()).bind(hashes).bind(me).execute(control.pool()).await?;
    audit(control, Some(me), "admin.two_step.on", None, "").await?;
    Ok(codes)
}

pub async fn two_step_off(control: &Db, me: &str, password: &str) -> Result<()> {
    my_password(control, me, password).await?;
    two_step_remove(control, me, me).await
}

/// Off without the phone: by another super admin, for someone who lost theirs. Kept in the activity trail with the name.
pub async fn two_step_reset(control: &Db, me: &str, id: &str) -> Result<()> {
    if me == id {
        return Err(StoreError::Conflict("Turn your own off with your password".into()));
    }
    two_step_remove(control, me, id).await
}

async fn two_step_remove(control: &Db, me: &str, id: &str) -> Result<()> {
    let name = admin_by_id(control, id).await?.name;
    sqlx::query(&control.sql("DELETE FROM two_step WHERE user_id = ?")).bind(id).execute(control.pool()).await?;
    audit(control, Some(me), "admin.two_step.off", None, &name).await
}

async fn open_session(control: &Db, id: &str) -> Result<(String, Admin)> {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let now = now_ms();
    sqlx::query(&control.sql("INSERT INTO platform_sessions (token_hash, admin_id, created_at, expires_at) VALUES (?, ?, ?, ?)"))
        .bind(token_hash(&token))
        .bind(id)
        .bind(now)
        .bind(now + SESSION_MS)
        .execute(control.pool())
        .await?;
    sqlx::query(&control.sql("UPDATE platform_admins SET last_login_at = ? WHERE id = ?")).bind(now).bind(id).execute(control.pool()).await?;
    audit(control, Some(id), "login", None, "").await?;
    Ok((token, admin_by_id(control, id).await?))
}

pub async fn admin_by_token(control: &Db, token: &str) -> Result<Admin> {
    let id: Option<String> = sqlx::query_scalar(&control.sql(
        "SELECT a.id FROM platform_sessions s JOIN platform_admins a ON a.id = s.admin_id WHERE s.token_hash = ? AND s.expires_at > ? AND a.status = 'active'",
    ))
    .bind(token_hash(token))
    .bind(now_ms())
    .fetch_optional(control.pool())
    .await?;
    admin_by_id(control, &id.ok_or(StoreError::NotFound)?).await
}

async fn admin_by_id(control: &Db, id: &str) -> Result<Admin> {
    sqlx::query_as(&control.sql("SELECT id, email, name FROM platform_admins WHERE id = ?"))
        .bind(id)
        .fetch_optional(control.pool())
        .await?
        .ok_or(StoreError::NotFound)
}

pub async fn logout(control: &Db, token: &str) -> Result<()> {
    sqlx::query(&control.sql("DELETE FROM platform_sessions WHERE token_hash = ?")).bind(token_hash(token)).execute(control.pool()).await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AuditRow {
    pub id: String,
    pub admin_name: Option<String>,
    pub action: String,
    pub tenant_id: Option<String>,
    pub detail: Option<String>,
    pub at: i64,
}

pub async fn audit(control: &Db, admin_id: Option<&str>, action: &str, tenant_id: Option<&str>, detail: &str) -> Result<()> {
    sqlx::query(&control.sql("INSERT INTO platform_audit (id, admin_id, action, tenant_id, detail, at) VALUES (?, ?, ?, ?, ?, ?)"))
        .bind(clinicflow_domain::new_id())
        .bind(admin_id)
        .bind(action)
        .bind(tenant_id)
        .bind(detail)
        .bind(now_ms())
        .execute(control.pool())
        .await?;
    Ok(())
}

pub async fn audit_list(control: &Db, tenant_id: Option<&str>, limit: i64) -> Result<Vec<AuditRow>> {
    let base =
        "SELECT l.id, a.name AS admin_name, l.action, l.tenant_id, l.detail, l.at FROM platform_audit l LEFT JOIN platform_admins a ON a.id = l.admin_id";
    let rows = match tenant_id {
        Some(t) => {
            sqlx::query_as(&control.sql(&format!("{base} WHERE l.tenant_id = ? ORDER BY l.at DESC LIMIT ?")))
                .bind(t)
                .bind(limit)
                .fetch_all(control.pool())
                .await?
        }
        None => sqlx::query_as(&control.sql(&format!("{base} ORDER BY l.at DESC LIMIT ?"))).bind(limit).fetch_all(control.pool()).await?,
    };
    Ok(rows)
}

// ---------- where company data goes ----------

/// Where a company's data is placed.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Place {
    /// A schema of its own in the common database.
    Shared,
    /// Its own database, created on our Postgres server.
    OurServer,
    /// Its own database at this connection address (own Postgres, Supabase).
    Url { url: String },
}

/// "db.abc.supabase.co:5432/postgres": host and database of a connection address, without user or password.
pub fn label_of(url: &str) -> String {
    if let Some(path) = url.strip_prefix("sqlite://") {
        let file = path.split('?').next().unwrap_or(path);
        return format!("file {}", file.rsplit('/').next().unwrap_or(file));
    }
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
    let (hostdb, query) = rest.split_once('?').unwrap_or((rest, ""));
    let socket = query.split('&').find_map(|kv| kv.strip_prefix("host=")).filter(|h| h.starts_with('/'));
    match (socket, hostdb.split_once('/')) {
        (Some(_), Some((_, db))) => format!("this server · {db}"),
        _ => hostdb.to_owned(),
    }
}

fn schema_for(slug: &str) -> String {
    format!("t_{}", slug.replace('-', "_"))
}

fn database_for(slug: &str) -> String {
    format!("clinicflow_t_{}", slug.replace('-', "_"))
}

/// a–z, 0–9 and `-`, 3–30 characters, starting with a letter, not reserved.
pub fn check_slug(slug: &str) -> Result<()> {
    let ok = (3..=30).contains(&slug.len())
        && slug.starts_with(|c: char| c.is_ascii_lowercase())
        && slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !slug.ends_with('-');
    if !ok {
        return Err(StoreError::Invalid("Account name: 3–30 small letters, digits or -, starting with a letter".into()));
    }
    if RESERVED.contains(&slug) {
        return Err(StoreError::Invalid(format!("\"{slug}\" is reserved; pick another account name")));
    }
    Ok(())
}

/// What checking a database found.
#[derive(Debug, Clone, Serialize)]
pub struct DbCheck {
    pub ok: bool,
    /// For people: what is wrong, or "Ready".
    pub message: String,
    pub version: Option<String>,
    pub label: String,
    /// The database already holds a ClinicFlow company's tables.
    pub ours: bool,
}

/// Check a supplied Postgres address: reachable, PostgreSQL 15+, can create tables, empty or already ours.
pub async fn check_database(url: &str) -> DbCheck {
    let label = label_of(url);
    let fail = |m: String| DbCheck { ok: false, message: m, version: None, label: label.clone(), ours: false };
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return fail("Paste a PostgreSQL connection address (postgresql://user:password@host:5432/database)".into());
    }
    if url.contains(".pooler.supabase.com:6543") {
        return fail(
            "This is Supabase's transaction pooler (port 6543), which ClinicFlow cannot use. Use the session pooler or the direct connection (port 5432)."
                .into(),
        );
    }
    match tokio::time::timeout(Duration::from_secs(20), inspect(url)).await {
        Err(_) => fail("No answer from the database within 20 seconds. Check the host, port and that it accepts outside connections.".into()),
        Ok(Err(e)) => fail(format!("Could not use this database: {}", clean_error(&e.to_string()))),
        Ok(Ok((version_num, version, tables, ours))) => {
            if version_num < 150_000 {
                return DbCheck { ok: false, message: format!("PostgreSQL {version} is too old; 15 or newer is needed"), version: Some(version), label, ours };
            }
            if !tables.is_empty() && !ours {
                let list = tables.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                return DbCheck {
                    ok: false,
                    message: format!("The database already has other tables ({list}…). Use an empty database."),
                    version: Some(version),
                    label,
                    ours,
                };
            }
            let message = if ours { "Ready (already holds ClinicFlow tables)".into() } else { "Ready (empty)".into() };
            DbCheck { ok: true, message, version: Some(version), label, ours }
        }
    }
}

/// Passwords never reach messages: drop anything that looks like a connection address.
fn clean_error(e: &str) -> String {
    e.split_whitespace().map(|w| if w.contains("://") || w.contains('@') { "[address]" } else { w }).collect::<Vec<_>>().join(" ")
}

async fn inspect(url: &str) -> Result<(i64, String, Vec<String>, bool)> {
    // One direct connection (not a pool): a refused or wrong address fails at once instead of being retried.
    sqlx::any::install_default_drivers();
    let mut conn = <sqlx::AnyConnection as sqlx::Connection>::connect(url).await?;
    let res = async {
        let num: String = sqlx::query_scalar("SELECT current_setting('server_version_num')").fetch_one(&mut conn).await?;
        let version: String = sqlx::query_scalar("SELECT current_setting('server_version')").fetch_one(&mut conn).await?;
        let tables: Vec<String> = sqlx::query_scalar("SELECT table_name::text FROM information_schema.tables WHERE table_schema = current_schema() ORDER BY 1")
            .fetch_all(&mut conn)
            .await?;
        let ours = tables.iter().any(|t| t == "schema_migrations") && tables.iter().any(|t| t == "change_log");
        let probe = format!("cf_probe_{}", clinicflow_domain::new_id().replace('-', "")[..12].to_lowercase());
        sqlx::query(&format!("CREATE TABLE {probe} (x BIGINT)")).execute(&mut conn).await?;
        sqlx::query(&format!("DROP TABLE {probe}")).execute(&mut conn).await?;
        Ok::<_, StoreError>((num.trim().parse::<i64>().unwrap_or(0), version.split_whitespace().next().unwrap_or("").to_owned(), tables, ours))
    }
    .await;
    let _ = sqlx::Connection::close(conn).await;
    res
}

/// What a company's data place looks like before it is used.
struct Prepared {
    kind: &'static str,
    schema: Option<String>,
    url: Option<String>,
    label: String,
    /// We made it in this step (so it may be dropped again if the rest fails).
    made_here: bool,
}

impl Tenants {
    async fn admin_db(url: &str) -> Result<Db> {
        let db = Db::connect(url, "provision").await?;
        if db.backend() != Backend::Postgres {
            db.close().await;
            return Err(StoreError::Invalid("The common database and our database server must be PostgreSQL".into()));
        }
        Ok(db)
    }

    async fn prepare(&self, slug: &str, place: &Place) -> Result<Prepared> {
        match place {
            Place::Shared => {
                let shared = self.places().shared.clone().ok_or_else(|| StoreError::Invalid("The common database is not set up on this server".into()))?;
                let schema = schema_for(slug);
                let admin = Tenants::admin_db(&shared).await?;
                let res = async {
                    let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM information_schema.schemata WHERE schema_name = $1")
                        .bind(&schema)
                        .fetch_optional(admin.pool())
                        .await?;
                    if exists.is_some() {
                        let tables: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = $1")
                            .bind(&schema)
                            .fetch_one(admin.pool())
                            .await?;
                        if tables > 0 {
                            return Err(StoreError::Conflict(format!("The common database already has data for \"{slug}\" (schema {schema})")));
                        }
                        return Ok(false);
                    }
                    admin.pool().execute(format!("CREATE SCHEMA \"{schema}\"").as_str()).await?;
                    Ok(true)
                }
                .await;
                admin.close().await;
                Ok(Prepared { kind: "shared", label: format!("common database · {schema}"), schema: Some(schema), url: None, made_here: res? })
            }
            Place::OurServer => {
                let server =
                    self.places().server.clone().ok_or_else(|| StoreError::Invalid("No database server is set up for own databases on this server".into()))?;
                let name = database_for(slug);
                let admin = Tenants::admin_db(&server).await?;
                let res = async {
                    let exists: Option<i32> =
                        sqlx::query_scalar("SELECT 1 FROM pg_database WHERE datname = $1").bind(&name).fetch_optional(admin.pool()).await?;
                    if exists.is_some() {
                        return Ok(false);
                    }
                    admin.pool().execute(format!("CREATE DATABASE {name}").as_str()).await?;
                    Ok::<_, StoreError>(true)
                }
                .await;
                admin.close().await;
                let made_here = res?;
                let url = postgres_database_url(&server, &name);
                if !made_here {
                    let c = check_database(&url).await;
                    if !c.ok || c.ours {
                        return Err(StoreError::Conflict(format!("Database {name} already exists on this server and is not empty")));
                    }
                }
                Ok(Prepared { kind: "own", label: label_of(&url), schema: None, url: Some(url), made_here })
            }
            Place::Url { url } => {
                let c = check_database(url).await;
                if !c.ok {
                    return Err(StoreError::Invalid(c.message));
                }
                if c.ours {
                    return Err(StoreError::Conflict("That database already holds a ClinicFlow company. Use an empty database.".into()));
                }
                Ok(Prepared { kind: "own", label: c.label, schema: None, url: Some(url.clone()), made_here: false })
            }
        }
    }

    /// Undo `prepare` when what we made is no longer wanted.
    async fn unprepare(&self, p: &Prepared) {
        if !p.made_here {
            return;
        }
        let res = match (p.kind, &p.schema, &p.url) {
            ("shared", Some(schema), _) => match self.places().shared.clone() {
                Some(shared) => drop_in(&shared, &format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE")).await,
                None => Ok(()),
            },
            (_, _, Some(url)) => match (self.places().server.clone(), url.rsplit('/').next()) {
                (Some(server), Some(last)) => {
                    let name = last.split('?').next().unwrap_or(last);
                    if valid_schema(name) { drop_in(&server, &format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")).await } else { Ok(()) }
                }
                _ => Ok(()),
            },
            _ => Ok(()),
        };
        if let Err(e) = res {
            tracing::warn!(error = %clean_error(&e.to_string()), "could not remove a half-made company database");
        }
    }

    /// A clinic PC that lost power while its clinic was being set up or restored: take the half-made one away, so the
    /// first screen is there again. Nobody has worked in it. A database still in use stays (no FORCE).
    pub async fn clear_unfinished(&self, files: &std::path::Path) -> Result<usize> {
        let mut cleared = 0;
        for t in self.list().await?.into_iter().filter(|t| t.status == "setting_up") {
            let (Some(server), name) = (self.places().server.clone(), database_for(&t.slug)) else { continue };
            if t.database_kind != "own" || !valid_schema(&name) {
                continue;
            }
            self.forget(&t.id).await;
            drop_in(&server, &format!("DROP DATABASE IF EXISTS {name}")).await?;
            let q = self.control().sql("DELETE FROM tenants WHERE id = ? AND status = 'setting_up'");
            sqlx::query(&q).bind(&t.id).execute(self.control().pool()).await?;
            let _ = std::fs::remove_dir_all(files.join(&t.slug));
            tracing::warn!(company = %t.slug, "a set-up that did not finish was cleared");
            cleared += 1;
        }
        Ok(cleared)
    }

    async fn tenant_by_id(&self, id: &str) -> Result<Tenant> {
        sqlx::query_as(&self.control().sql(&format!("SELECT {TENANT_COLS} FROM tenants WHERE id = ?")))
            .bind(id)
            .fetch_optional(self.control().pool())
            .await?
            .ok_or(StoreError::NotFound)
    }

    /// Every company, newest first.
    pub async fn list(&self) -> Result<Vec<Tenant>> {
        Ok(sqlx::query_as(&format!("SELECT {TENANT_COLS} FROM tenants ORDER BY created_at DESC")).fetch_all(self.control().pool()).await?)
    }

    /// Super admin › New company. Nothing is left half-made when a step fails.
    pub async fn create_company(&self, slug: &str, modules: &str, wa_limit: i64, place: &Place, company: &Company, admin_id: Option<&str>) -> Result<Tenant> {
        company.check()?;
        let t =
            self.create_with(slug, company.name.trim(), modules, wa_limit, place, |db: Db| async move { setup::company(&db, company).await.map(drop) }).await?;
        audit(self.control(), admin_id, "company.create", Some(&t.id), &format!("{slug} · {}", t.database_label.clone().unwrap_or_default())).await?;
        Ok(t)
    }

    /// Make a company's database, then fill it with `fill` (a new company's first clinic and owner, or a clinic PC's
    /// first copy from the cloud). If anything fails, the company and what was made for it are removed again.
    pub async fn create_with<F, Fut>(&self, slug: &str, name: &str, modules: &str, wa_limit: i64, place: &Place, fill: F) -> Result<Tenant>
    where
        F: FnOnce(Db) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.create_at(slug, name, modules, wa_limit, place, crate::sync::schema_version(), fill).await
    }

    /// [`Tenants::create_with`], where `fill` finds the tables of an older ClinicFlow (a backup); they are brought up
    /// to date after it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn create_at<F, Fut>(&self, slug: &str, name: &str, modules: &str, wa_limit: i64, place: &Place, schema: i64, fill: F) -> Result<Tenant>
    where
        F: FnOnce(Db) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        check_slug(slug)?;
        let taken: i64 =
            sqlx::query_scalar(&self.control().sql("SELECT COUNT(*) FROM tenants WHERE slug = ?")).bind(slug).fetch_one(self.control().pool()).await?;
        if taken > 0 {
            return Err(StoreError::Conflict(format!("The account name \"{slug}\" is taken")));
        }
        let prepared = self.prepare(slug, place).await?;
        let id = clinicflow_domain::new_id();
        let sealed = match &prepared.url {
            Some(u) => self.sealer().seal(u)?,
            None => String::new(),
        };
        let inserted = sqlx::query(&self.control().sql(
            "INSERT INTO tenants (id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status, database_kind, schema_name, database_label, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, 'setting_up', ?, ?, ?, ?)",
        ))
        .bind(&id)
        .bind(slug)
        .bind(name.trim())
        .bind(sealed)
        .bind(modules)
        .bind(wa_limit)
        .bind(prepared.kind)
        .bind(&prepared.schema)
        .bind(&prepared.label)
        .bind(now_ms())
        .execute(self.control().pool())
        .await;
        if let Err(e) = inserted {
            self.unprepare(&prepared).await;
            return Err(e.into());
        }
        let setup = async {
            let t = self.tenant_by_id(&id).await?;
            if schema < crate::sync::schema_version() {
                let old = self.open(&t).await?;
                let filled = async {
                    old.migrate_tenant_to(schema).await?;
                    fill(old.clone()).await
                }
                .await;
                old.close().await;
                filled?;
                self.db(&t).await?;
            } else {
                fill(self.db(&t).await?).await?;
            }
            sqlx::query(&self.control().sql("UPDATE tenants SET status = 'active' WHERE id = ?")).bind(&id).execute(self.control().pool()).await?;
            Ok::<_, StoreError>(())
        }
        .await;
        if let Err(e) = setup {
            self.forget(&id).await;
            let _ = sqlx::query(&self.control().sql("DELETE FROM tenants WHERE id = ?")).bind(&id).execute(self.control().pool()).await;
            self.unprepare(&prepared).await;
            return Err(e);
        }
        self.tenant_by_id(&id).await
    }

    pub async fn set_status(&self, id: &str, status: &str, admin_id: Option<&str>) -> Result<Tenant> {
        if status != "active" && status != "paused" {
            return Err(StoreError::Invalid("Status is active or paused".into()));
        }
        let t = self.tenant_by_id(id).await?;
        if t.status != "active" && t.status != "paused" {
            return Err(StoreError::Conflict(format!("The company is {}; wait for it to finish", t.status.replace('_', " "))));
        }
        sqlx::query(&self.control().sql("UPDATE tenants SET status = ? WHERE id = ?")).bind(status).bind(id).execute(self.control().pool()).await?;
        audit(self.control(), admin_id, &format!("company.{}", if status == "paused" { "pause" } else { "resume" }), Some(id), "").await?;
        self.tenant_by_id(id).await
    }

    pub async fn set_modules(&self, id: &str, modules: &str, admin_id: Option<&str>) -> Result<Tenant> {
        let clean: Vec<&str> = modules.split(',').map(str::trim).filter(|m| !m.is_empty()).collect();
        if clean.iter().any(|m| !m.chars().all(|c| c.is_ascii_lowercase() || c == '_')) {
            return Err(StoreError::Invalid("Module names are small letters".into()));
        }
        // Those an add-on gives are not the plan's own: they go when the add-on goes.
        let extra = crate::addons::of(self.control(), id).await?;
        let own: Vec<&str> = clean.iter().copied().filter(|m| !extra.iter().any(|a| a.gives.strip_prefix("module:") == Some(*m))).collect();
        sqlx::query(&self.control().sql("UPDATE tenants SET modules = ?, plan_modules = ? WHERE id = ?"))
            .bind(clean.join(","))
            .bind(own.join(","))
            .bind(id)
            .execute(self.control().pool())
            .await?;
        audit(self.control(), admin_id, "company.modules", Some(id), &clean.join(",")).await?;
        self.tenant_by_id(id).await
    }

    /// Super admin › Company › Move to its own database (doc 18). The company stays where it was on any failure.
    pub async fn move_to_own(&self, id: &str, place: &Place, admin_id: Option<&str>) -> Result<Tenant> {
        if *place == Place::Shared {
            return Err(StoreError::Invalid("Pick its own database: on our server, or a connection address".into()));
        }
        let t = self.tenant_by_id(id).await?;
        if t.database_kind != "shared" {
            return Err(StoreError::Conflict("This company already has its own database".into()));
        }
        if t.status != "active" && t.status != "paused" {
            return Err(StoreError::Conflict(format!("The company is {}; wait for it to finish", t.status.replace('_', " "))));
        }
        let before = t.status.clone();
        sqlx::query(&self.control().sql("UPDATE tenants SET status = 'moving', last_error = NULL WHERE id = ?"))
            .bind(id)
            .execute(self.control().pool())
            .await?;
        self.forget(id).await;
        audit(self.control(), admin_id, "company.move.start", Some(id), "").await?;

        let result = self.copy_out(&t, place).await;
        match result {
            Ok((prepared, url, counts)) => {
                sqlx::query(&self.control().sql(
                    "UPDATE tenants SET database_kind = 'own', database_url_sealed = ?, schema_name = NULL, old_schema_name = ?, database_label = ?, \
                     status = ?, moved_at = ?, last_error = NULL WHERE id = ?",
                ))
                .bind(self.sealer().seal(&url)?)
                .bind(&t.schema_name)
                .bind(&prepared.label)
                .bind(&before)
                .bind(now_ms())
                .bind(id)
                .execute(self.control().pool())
                .await?;
                let rows: i64 = counts.iter().map(|(_, n)| n).sum();
                audit(self.control(), admin_id, "company.move.done", Some(id), &format!("{} tables, {rows} rows → {}", counts.len(), prepared.label)).await?;
                self.tenant_by_id(id).await
            }
            Err((prepared, e)) => {
                if let Some(p) = prepared {
                    self.unprepare(&p).await;
                }
                let msg = clean_error(&e.to_string());
                sqlx::query(&self.control().sql("UPDATE tenants SET status = ?, last_error = ? WHERE id = ?"))
                    .bind(&before)
                    .bind(&msg)
                    .bind(id)
                    .execute(self.control().pool())
                    .await?;
                audit(self.control(), admin_id, "company.move.failed", Some(id), &msg).await?;
                Err(e)
            }
        }
    }

    /// Copy every table of the company's schema into a new database, then compare row counts.
    #[allow(clippy::result_large_err)] // private, called once; the error carries what to clean up
    async fn copy_out(&self, t: &Tenant, place: &Place) -> std::result::Result<(Prepared, String, Vec<(String, i64)>), (Option<Prepared>, StoreError)> {
        let schema = t.schema_name.clone().ok_or((None, StoreError::Invalid("Company has no schema".into())))?;
        let prepared = self.prepare(&t.slug, place).await.map_err(|e| (None, e))?;
        let url = prepared.url.clone().unwrap_or_default();
        let res = async {
            let source = self.open(t).await?;
            let target = Db::connect(&url, "move").await?;
            let out = async {
                source.migrate_tenant().await?; // the source is up to date, so both sides have the same tables
                target.migrate_tenant().await?;
                copy_tables(&source, &schema, &target).await
            }
            .await;
            source.close().await;
            target.close().await;
            out
        }
        .await;
        match res {
            Ok(counts) => Ok((prepared, url, counts)),
            Err(e) => Err((Some(prepared), e)),
        }
    }

    /// After a move: drop the company's old schema from the common database.
    pub async fn remove_old_copy(&self, id: &str, admin_id: Option<&str>) -> Result<Tenant> {
        let t = self.tenant_by_id(id).await?;
        let schema = t.old_schema_name.clone().ok_or_else(|| StoreError::Conflict("There is no old copy to remove".into()))?;
        if t.database_kind != "own" || !valid_schema(&schema) {
            return Err(StoreError::Conflict("The company still uses the common database".into()));
        }
        let shared = self.places().shared.clone().ok_or_else(|| StoreError::Invalid("The common database is not set up on this server".into()))?;
        drop_in(&shared, &format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE")).await?;
        sqlx::query(&self.control().sql("UPDATE tenants SET old_schema_name = NULL WHERE id = ?")).bind(id).execute(self.control().pool()).await?;
        audit(self.control(), admin_id, "company.remove_old_copy", Some(id), &schema).await?;
        self.tenant_by_id(id).await
    }

    /// Facts for super admin › Overview.
    pub async fn overview(&self) -> Result<Overview> {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT database_kind, status FROM tenants").fetch_all(self.control().pool()).await?;
        let shared = match self.places().shared.clone() {
            Some(url) => Some(match check_version(&url).await {
                Ok(v) => format!("{} · PostgreSQL {v}", label_of(&url)),
                Err(e) => format!("{} · not reachable: {}", label_of(&url), clean_error(&e.to_string())),
            }),
            None => None,
        };
        Ok(Overview {
            companies: rows.len() as i64,
            in_common: rows.iter().filter(|(k, _)| k == "shared").count() as i64,
            in_own: rows.iter().filter(|(k, _)| k == "own").count() as i64,
            paused: rows.iter().filter(|(_, s)| s == "paused").count() as i64,
            common_database: shared,
            our_server: self.places().server.as_deref().map(label_of),
            control_database: label_of_control(self.control()).to_owned(),
        })
    }
}

fn label_of_control(db: &Db) -> &'static str {
    match db.backend() {
        Backend::Postgres => "PostgreSQL",
        Backend::Sqlite => "SQLite file",
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub companies: i64,
    pub in_common: i64,
    pub in_own: i64,
    pub paused: i64,
    /// None: the common database is not set up on this server.
    pub common_database: Option<String>,
    pub our_server: Option<String>,
    pub control_database: String,
}

/// The database server, for super admin › Server. Sizes are only known on PostgreSQL.
#[derive(Debug, Clone, Serialize)]
pub struct DatabaseFacts {
    pub version: String,
    pub databases: i64,
    pub size: Option<i64>,
    pub connections: Option<i64>,
    pub most_connections: Option<i64>,
}

impl Tenants {
    pub async fn database_facts(&self) -> Result<DatabaseFacts> {
        let c = self.control();
        if c.backend() != crate::Backend::Postgres {
            let v: String = sqlx::query_scalar("SELECT sqlite_version()").fetch_one(c.pool()).await?;
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tenants").fetch_one(c.pool()).await?;
            return Ok(DatabaseFacts { version: format!("SQLite {v}"), databases: n + 1, size: None, connections: None, most_connections: None });
        }
        let v: String = sqlx::query_scalar("SELECT current_setting('server_version')").fetch_one(c.pool()).await?;
        // Ours only: the server may hold other apps' databases.
        let (databases, size): (i64, i64) = sqlx::query_as(
            "SELECT CAST(COUNT(*) AS BIGINT), CAST(COALESCE(SUM(pg_database_size(oid)), 0) AS BIGINT) FROM pg_database WHERE pg_get_userbyid(datdba) = current_user",
        )
        .fetch_one(c.pool())
        .await?;
        let (now, most): (i64, i64) = sqlx::query_as(
            "SELECT CAST((SELECT COUNT(*) FROM pg_stat_activity WHERE datname IS NOT NULL) AS BIGINT), CAST(current_setting('max_connections') AS BIGINT)",
        )
        .fetch_one(c.pool())
        .await?;
        Ok(DatabaseFacts {
            version: format!("PostgreSQL {}", v.split_whitespace().next().unwrap_or_default()),
            databases,
            size: Some(size),
            connections: Some(now),
            most_connections: Some(most),
        })
    }
}

async fn check_version(url: &str) -> Result<String> {
    let db = Db::connect(url, "check").await?;
    let v: Result<String> = sqlx::query_scalar("SELECT current_setting('server_version')").fetch_one(db.pool()).await.map_err(Into::into);
    db.close().await;
    Ok(v?.split_whitespace().next().unwrap_or("").to_owned())
}

async fn drop_in(server_url: &str, statement: &str) -> Result<()> {
    let db = Tenants::admin_db(server_url).await?;
    let r = db.pool().execute(statement).await;
    db.close().await;
    r?;
    Ok(())
}

/// Copy all tables (except the migration record) from `schema` (read through `source`) into `target`, in one
/// transaction; then compare row counts. Columns are TEXT or BIGINT (doc 18).
async fn copy_tables(source: &Db, schema: &str, target: &Db) -> Result<Vec<(String, i64)>> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = $1 AND table_type = 'BASE TABLE' AND table_name <> 'schema_migrations' ORDER BY 1",
    )
    .bind(schema)
    .fetch_all(source.pool())
    .await?;
    let mut tx = target.pool().begin().await?;
    let mut counts = Vec::new();
    for table in &tables {
        let cols: Vec<(String, String)> = sqlx::query_as(
            "SELECT column_name::text, data_type::text FROM information_schema.columns WHERE table_schema = $1 AND table_name = $2 ORDER BY ordinal_position",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(source.pool())
        .await?;
        let ints: Vec<bool> = cols
            .iter()
            .map(|(c, ty)| match ty.as_str() {
                "bigint" | "integer" | "smallint" => Ok(true),
                "text" | "character varying" => Ok(false),
                other => Err(StoreError::Invalid(format!("{table}.{c}: column type {other} cannot be copied"))),
            })
            .collect::<Result<_>>()?;
        let names = cols.iter().map(|(c, _)| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
        sqlx::query(&format!("DELETE FROM \"{table}\"")).execute(&mut *tx).await?;
        let rows = sqlx::query(&format!("SELECT {names} FROM \"{table}\"")).fetch_all(source.pool()).await?;
        let per_batch = (60_000 / cols.len().max(1)).clamp(1, 500);
        for chunk in rows.chunks(per_batch) {
            let mut n = 0;
            let values = chunk
                .iter()
                .map(|_| {
                    let marks = (0..cols.len())
                        .map(|_| {
                            n += 1;
                            format!("${n}")
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("({marks})")
                })
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!("INSERT INTO \"{table}\" ({names}) VALUES {values}");
            let mut q = sqlx::query(&sql);
            for row in chunk {
                for (i, int) in ints.iter().enumerate() {
                    q = if *int { q.bind(row.try_get::<Option<i64>, _>(i)?) } else { q.bind(row.try_get::<Option<String>, _>(i)?) };
                }
            }
            q.execute(&mut *tx).await?;
        }
        counts.push((table.clone(), rows.len() as i64));
    }
    for (table, n) in &counts {
        let got: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM \"{table}\"")).fetch_one(&mut *tx).await?;
        if got != *n {
            return Err(StoreError::Conflict(format!("{table}: copied {got} rows of {n}; nothing was switched")));
        }
    }
    tx.commit().await?;
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_never_show_passwords() {
        assert_eq!(
            label_of("postgresql://postgres.abc:secret@aws-0-ap-south-1.pooler.supabase.com:5432/postgres"),
            "aws-0-ap-south-1.pooler.supabase.com:5432/postgres"
        );
        assert_eq!(label_of("postgres://u:p@db.x.supabase.co:5432/postgres?sslmode=require"), "db.x.supabase.co:5432/postgres");
        assert_eq!(label_of("postgres://clinicflow2@localhost/clinicflow_t_care?host=/var/run/postgresql"), "this server · clinicflow_t_care");
        assert_eq!(label_of("sqlite:///data/tenant-demo.db?mode=rwc"), "file tenant-demo.db");
        assert!(!clean_error("error connecting to postgres://u:secret@h/db").contains("secret"));
    }

    #[test]
    fn account_names() {
        assert!(check_slug("al-shifa").is_ok());
        assert!(check_slug("platform").is_err());
        assert!(check_slug("Al").is_err());
        assert!(check_slug("1abc").is_err());
        assert!(check_slug("abc-").is_err());
        assert_eq!(schema_for("al-shifa"), "t_al_shifa");
        assert_eq!(database_for("al-shifa"), "clinicflow_t_al_shifa");
    }
}
