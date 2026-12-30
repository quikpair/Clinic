use crate::live::Live;
use crate::{Result, migrate};
use clinicflow_domain::hlc::Clock;
use serde_json::Value;
use sqlx::any::{AnyPoolOptions, install_default_drivers};
use sqlx::{Any, AnyPool, Executor};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Postgres,
    Sqlite,
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Today's clinic day `YYYY-MM-DD` (India time; clinics are in IST).
pub fn today() -> String {
    day_of(now_ms())
}

pub fn day_of(ms: i64) -> String {
    let ist = time::OffsetDateTime::from_unix_timestamp(ms / 1000 + 19_800).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{:04}-{:02}-{:02}", ist.year(), ist.month() as u8, ist.day())
}

/// `2026-12-30-1305`, clinic time: for file names, which then sort by time.
pub fn local_stamp(ms: i64) -> String {
    let ist = time::OffsetDateTime::from_unix_timestamp(ms / 1000 + 19_800).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{}-{:02}{:02}{:02}", day_of(ms), ist.hour(), ist.minute(), ist.second())
}

/// Midnight IST of a `YYYY-MM-DD` day, in Unix ms (0 when the day does not parse).
pub fn day_ms(day: &str) -> i64 {
    let p = |r: std::ops::Range<usize>| day.get(r).and_then(|x| x.parse::<i64>().ok());
    let (Some(y), Some(m), Some(d)) = (p(0..4), p(5..7), p(8..10)) else { return 0 };
    let Ok(month) = time::Month::try_from(m as u8) else { return 0 };
    match time::Date::from_calendar_date(y as i32, month, d as u8) {
        Ok(date) => (date.midnight().assume_utc().unix_timestamp() - 19_800) * 1000,
        Err(_) => 0,
    }
}

/// A connection pool to one database plus this device's identity and clock.
#[derive(Clone)]
pub struct Db {
    pool: AnyPool,
    backend: Backend,
    device_id: Arc<str>,
    clock: Arc<Mutex<Clock>>,
    live: Arc<Live>,
    /// Who is working through this handle, for the activity log.
    actor: Option<Arc<str>>,
}

impl Db {
    /// The same database, with what it changes noted as this person's.
    pub fn acting(&self, user_id: &str) -> Db {
        Db { actor: Some(user_id.into()), ..self.clone() }
    }

    /// Who waits for changes here.
    pub fn live(&self) -> &Live {
        &self.live
    }

    /// Is this the same open database?
    pub fn same(&self, other: &Db) -> bool {
        Arc::ptr_eq(&self.clock, &other.clock)
    }

    /// `postgres://…` or `sqlite://path/file.db`. The SQLite file is created when missing.
    pub async fn connect(url: &str, device_id: &str) -> Result<Db> {
        Db::open(url, device_id, None).await
    }

    /// A company's schema inside the common Postgres database: every connection works in that schema only
    /// (`search_path`), so the same unqualified SQL reads and writes that company's tables (doc 18).
    pub async fn connect_in_schema(url: &str, schema: &str, device_id: &str) -> Result<Db> {
        if !valid_schema(schema) || !url.starts_with("postgres") {
            return Err(crate::StoreError::Invalid(format!("schema {schema:?} needs a Postgres database and a-z, 0-9, _")));
        }
        Db::open(url, device_id, Some(schema.to_owned())).await
    }

    async fn open(url: &str, device_id: &str, schema: Option<String>) -> Result<Db> {
        install_default_drivers();
        let backend = if url.starts_with("postgres") { Backend::Postgres } else { Backend::Sqlite };
        let url = if backend == Backend::Sqlite && !url.contains("mode=") {
            format!("{url}{}mode=rwc", if url.contains('?') { '&' } else { '?' })
        } else {
            url.to_owned()
        };
        // Companies in the common database share its server: fewer connections each, and idle ones are closed.
        let max = match (backend, &schema) {
            (Backend::Sqlite, _) => 4,
            (Backend::Postgres, Some(_)) => 4,
            (Backend::Postgres, None) => 10,
        };
        // A Postgres server that does not answer must not hold a request for long.
        let wait = std::time::Duration::from_secs(if backend == Backend::Postgres { 10 } else { 30 });
        let pool = AnyPoolOptions::new()
            .max_connections(max)
            .acquire_timeout(wait)
            .idle_timeout(std::time::Duration::from_secs(300))
            .after_connect(move |conn, _| {
                let schema = schema.clone();
                Box::pin(async move {
                    if let Some(schema) = schema {
                        conn.execute(format!("SET search_path TO \"{schema}\"").as_str()).await?;
                    }
                    if backend == Backend::Sqlite {
                        conn.execute("PRAGMA journal_mode = WAL").await?;
                        conn.execute("PRAGMA busy_timeout = 5000").await?;
                        conn.execute("PRAGMA synchronous = NORMAL").await?;
                    }
                    Ok(())
                })
            })
            .connect(&url)
            .await?;
        Ok(Db { pool, backend, device_id: device_id.into(), clock: Arc::new(Mutex::new(Clock::default())), live: Arc::new(Live::new(now_ms())), actor: None })
    }

    /// Only the first `n` migrations: the tables as an older ClinicFlow had them, for restoring its backup.
    pub(crate) async fn migrate_tenant_to(&self, n: i64) -> Result<()> {
        migrate::run(self, &migrate::TENANT[..migrate::TENANT.len().min(n.max(1) as usize)]).await
    }

    pub async fn migrate_tenant(&self) -> Result<()> {
        migrate::run(self, migrate::TENANT).await?;
        // Go on after the newest change here, also when this computer's clock was put back while it was off.
        let made: Option<i64> = sqlx::query_scalar("SELECT MAX(hlc) FROM change_log").fetch_one(self.pool()).await?;
        let seen = crate::sync::state(self, crate::sync::CLOCK).await?.and_then(|s| s.parse().ok()).unwrap_or(0);
        self.set_clock(made.unwrap_or(0).max(seen));
        Ok(())
    }

    /// The newest stamp given or seen here.
    pub fn clock_now(&self) -> i64 {
        self.clock.lock().map(|c| c.last().0).unwrap_or(0)
    }

    pub(crate) fn set_clock(&self, stamp: i64) {
        if let Ok(mut c) = self.clock.lock() {
            *c = Clock::new(clinicflow_domain::hlc::Hlc(stamp));
        }
    }

    pub async fn migrate_control(&self) -> Result<()> {
        migrate::run(self, migrate::CONTROL).await
    }

    /// Close every connection (before a company is moved, or a database dropped).
    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn pool(&self) -> &AnyPool {
        &self.pool
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Rewrite `?` placeholders for the backend.
    pub fn sql(&self, q: &str) -> String {
        rewrite(self.backend, q)
    }

    pub fn hlc(&self) -> i64 {
        self.clock.lock().map(|mut c| c.tick(now_ms()).0).unwrap_or_else(|_| now_ms() << 16)
    }

    /// Move this clock past a timestamp that came from another device (sync), so later local changes order after it.
    pub fn observe(&self, remote: i64) {
        if let Ok(mut c) = self.clock.lock() {
            c.observe(clinicflow_domain::hlc::Hlc(remote), now_ms());
        }
    }

    /// One write transaction. On SQLite it takes the write lock up front (`BEGIN IMMEDIATE`): a transaction that reads
    /// first and writes later would otherwise fail at once with "database is locked" when another write landed in
    /// between (busy_timeout does not help there). Writers then simply wait their turn.
    pub async fn begin(&self) -> Result<Tx> {
        let tx = match self.backend {
            Backend::Sqlite => self.pool.begin_with("BEGIN IMMEDIATE").await?,
            Backend::Postgres => self.pool.begin().await?,
        };
        Ok(Tx { tx, db: self.clone(), touched: BTreeSet::new() })
    }
}

/// A Postgres schema or database name we create: starts with a letter; a-z, 0-9 and `_`; at most 63 characters.
pub fn valid_schema(name: &str) -> bool {
    name.len() <= 63 && name.starts_with(|c: char| c.is_ascii_lowercase()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub(crate) fn rewrite(backend: Backend, q: &str) -> String {
    if backend == Backend::Sqlite {
        return q.to_owned();
    }
    let mut out = String::with_capacity(q.len() + 16);
    let mut n = 0;
    for ch in q.chars() {
        if ch == '?' {
            n += 1;
            out.push('$');
            out.push_str(&n.to_string());
        } else {
            out.push(ch);
        }
    }
    out
}

/// A transaction. Use [`Tx::log`] after each write to a synced table.
pub struct Tx {
    pub tx: sqlx::Transaction<'static, Any>,
    db: Db,
    touched: BTreeSet<String>,
}

impl Tx {
    pub fn sql(&self, q: &str) -> String {
        self.db.sql(q)
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub fn device(&self) -> String {
        self.db.device_id.to_string()
    }

    pub fn hlc(&self) -> i64 {
        self.db.hlc()
    }

    pub fn conn(&mut self) -> &mut sqlx::AnyConnection {
        &mut self.tx
    }

    /// Append a change to the change log (same transaction), so sync can replay it on other devices.
    pub async fn log(&mut self, table: &str, row_id: &str, op: &str, data: &Value) -> Result<()> {
        let q = self.sql("INSERT INTO change_log (id, hlc, device_id, table_name, row_id, op, data, user_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?)");
        sqlx::query(&q)
            .bind(clinicflow_domain::new_id())
            .bind(self.hlc())
            .bind(self.device())
            .bind(table)
            .bind(row_id)
            .bind(op)
            .bind(data.to_string())
            .bind(self.db.actor.as_deref())
            .execute(&mut *self.tx)
            .await?;
        self.touch(table);
        Ok(())
    }

    /// Screens showing `table` load again once this is committed.
    pub fn touch(&mut self, table: &str) {
        if !self.touched.contains(table) {
            self.touched.insert(table.to_owned());
        }
    }

    /// Make sure a series hands out nothing below `next` (numbers already used on another device).
    pub async fn number_at_least(&mut self, key: &str, scope: &str, period: &str, next: i64) -> Result<()> {
        let q = self.sql(
            "INSERT INTO number_sequences (key, scope, period, next_value, last_value) VALUES (?, ?, ?, ?, 999999999) \
             ON CONFLICT (key, scope, period) DO UPDATE SET next_value = CASE WHEN number_sequences.next_value < excluded.next_value THEN excluded.next_value ELSE number_sequences.next_value END",
        );
        sqlx::query(&q).bind(key).bind(scope).bind(period).bind(next).execute(&mut *self.tx).await?;
        Ok(())
    }

    /// Next number in a series (`number_sequences`, today's key/scope/period). Creates the series at 1 when new.
    pub async fn next_number(&mut self, key: &str, scope: &str, period: &str) -> Result<i64> {
        let ins = self.sql("INSERT INTO number_sequences (key, scope, period, next_value, last_value) VALUES (?, ?, ?, 1, 999999999) ON CONFLICT (key, scope, period) DO NOTHING");
        sqlx::query(&ins).bind(key).bind(scope).bind(period).execute(&mut *self.tx).await?;
        let up = self.sql("UPDATE number_sequences SET next_value = next_value + 1 WHERE key = ? AND scope = ? AND period = ? AND next_value <= last_value RETURNING next_value - 1");
        let n: Option<i64> = sqlx::query_scalar(&up).bind(key).bind(scope).bind(period).fetch_optional(&mut *self.tx).await?;
        n.ok_or_else(|| crate::StoreError::Conflict(format!("number series {key} is used up")))
    }

    /// A human number from one of today's series, e.g. `PMN/INV/2612/00418`. The template can be overridden in
    /// `organization_settings` under `numbering.<key>`.
    ///
    /// On a clinic PC connected to the cloud (D-4) the PC's code goes into the number and the PC counts on its own
    /// (`PMN/INV/2612/S1/00001`), except MRNs, which come from the block the cloud reserved for this PC
    /// (`ASC-000123`); only when that block is used up offline does the MRN carry the PC code (`ASC-S1-000001`).
    pub async fn issue_number(&mut self, series: clinicflow_domain::numbering::Series, clinic_id: &str) -> Result<String> {
        let day = crate::today();
        let scope = if series.per_clinic { clinic_id } else { "" };
        let period = series.reset.period(&day);
        let node = crate::sync::node_code(self).await?;
        let (seq, node_in_number) = match &node {
            None => (self.next_number(series.key, scope, &period).await?, None),
            Some(code) if series.key == clinicflow_domain::numbering::MRN.key => match crate::sync::take_mrn(self).await? {
                Some(n) => (n, None),
                None => (self.next_number(series.key, &format!("{scope}@{code}"), &period).await?, Some(code.clone())),
            },
            Some(code) => (self.next_number(series.key, &format!("{scope}@{code}"), &period).await?, Some(code.clone())),
        };
        let org = self.setting("organization.code").await?.unwrap_or_else(|| "CF".into());
        let template = self.setting(&format!("numbering.{}", series.key)).await?.unwrap_or_else(|| series.template.into());
        let template = match &node_in_number {
            Some(code) => clinicflow_domain::numbering::with_node(&template, code),
            None => template,
        };
        let clinic: Option<String> =
            sqlx::query_scalar(&self.sql("SELECT code FROM clinics WHERE id = ?")).bind(clinic_id).fetch_optional(&mut *self.tx).await?;
        Ok(clinicflow_domain::numbering::format(&template, seq, &day, &org, &clinic.unwrap_or_else(|| "C".into())))
    }

    /// A text setting (stored as JSON, like today's `organization_settings.value`).
    pub async fn setting(&mut self, key: &str) -> Result<Option<String>> {
        let v: Option<String> = sqlx::query_scalar(&self.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
            .bind(key)
            .fetch_optional(&mut *self.tx)
            .await?;
        Ok(v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v)))
    }

    /// Insert-or-replace a setting (value stored as JSON text), logged for sync.
    pub async fn set_setting(&mut self, key: &str, value: &str) -> Result<()> {
        let json = serde_json::Value::String(value.into()).to_string();
        let (hlc, dev) = (self.hlc(), self.device());
        let q = self.sql("INSERT INTO organization_settings (key, value, version, updated_at, updated_by_device) VALUES (?, ?, 1, ?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value, version = organization_settings.version + 1, updated_at = excluded.updated_at, updated_by_device = excluded.updated_by_device");
        sqlx::query(&q).bind(key).bind(&json).bind(hlc).bind(dev).execute(&mut *self.tx).await?;
        self.log("organization_settings", key, "upsert", &serde_json::json!({"value": value})).await
    }

    pub async fn commit(self) -> Result<()> {
        self.tx.commit().await?;
        self.db.live.tell(self.touched);
        Ok(())
    }
    /// Undo everything now (dropping a Tx also rolls back, but later, in the background).
    pub async fn rollback(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders() {
        assert_eq!(rewrite(Backend::Postgres, "a = ? AND b = ?"), "a = $1 AND b = $2");
        assert_eq!(rewrite(Backend::Sqlite, "a = ?"), "a = ?");
        assert_eq!(day_of(1_766_400_000_000), "2025-12-22");
    }
}
