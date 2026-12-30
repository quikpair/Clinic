//! Control plane: tenants and their databases (one database per tenant, decision D-3), and the WhatsApp number
//! directory that routes webhooks to the right tenant.

use crate::{Db, Result, Sealer, StoreError, now_ms};
use serde::Serialize;
use sqlx::Executor;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Tenant {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(skip)]
    pub database_url_sealed: String,
    pub modules: String,
    pub whatsapp_numbers_limit: i64,
    /// active · paused · setting_up · moving
    pub status: String,
    /// shared (a schema in the common database) · own (its own database)
    pub database_kind: String,
    pub schema_name: Option<String>,
    /// Where the data lives, for people: host and database, never the password.
    pub database_label: Option<String>,
    /// After a move: the copy still in the common database.
    pub old_schema_name: Option<String>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub moved_at: Option<i64>,
}

pub(crate) const TENANT_COLS: &str = "id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status, database_kind, schema_name, \
    database_label, old_schema_name, last_error, created_at, moved_at";

/// Where company data can be placed (doc 18): the common database, and a Postgres server for own databases.
#[derive(Clone, Default)]
pub struct Places {
    /// `SHARED_DATABASE_URL`: the common company database (each company in its own schema).
    pub shared: Option<String>,
    /// `TENANT_DATABASE_SERVER`: our Postgres server, where "own database" is created.
    pub server: Option<String>,
}

impl Tenant {
    pub fn has_module(&self, m: &str) -> bool {
        self.modules.split(',').any(|x| x.trim() == m)
    }
}

/// How long a database that did not answer is left alone before it is tried again.
const DOWN_FOR_MS: i64 = 15_000;

/// Opens each tenant's database on first use and keeps the pool.
#[derive(Clone)]
pub struct Tenants {
    control: Db,
    sealer: Sealer,
    device_id: Arc<str>,
    pools: Arc<RwLock<HashMap<String, Db>>>,
    /// One opening at a time for each company, never holding up the others.
    opening: Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    /// Companies whose database did not answer a moment ago (when).
    down: Arc<std::sync::Mutex<HashMap<String, i64>>>,
    places: Arc<Places>,
}

impl Tenants {
    pub fn new(control: Db, sealer: Sealer) -> Tenants {
        let device_id = control.device_id().into();
        Tenants { control, sealer, device_id, pools: Default::default(), opening: Default::default(), down: Default::default(), places: Default::default() }
    }

    /// Where new company data can go (the common database, our Postgres server).
    pub fn with_places(mut self, places: Places) -> Tenants {
        self.places = Arc::new(places);
        self
    }

    pub fn places(&self) -> &Places {
        &self.places
    }

    pub fn sealer(&self) -> &Sealer {
        &self.sealer
    }

    pub fn control(&self) -> &Db {
        &self.control
    }

    pub async fn create(&self, slug: &str, name: &str, database_url: &str, modules: &str, wa_limit: i64) -> Result<Tenant> {
        let id = clinicflow_domain::new_id();
        let sealed = self.sealer.seal(database_url)?;
        sqlx::query(&self.control.sql(
            "INSERT INTO tenants (id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status, database_kind, database_label, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, 'active', 'own', ?, ?)",
        ))
        .bind(&id)
        .bind(slug)
        .bind(name)
        .bind(sealed)
        .bind(modules)
        .bind(wa_limit)
        .bind(crate::platform::label_of(database_url))
        .bind(now_ms())
        .execute(self.control.pool())
        .await?;
        let t = self.by_id(&id).await?;
        self.db(&t).await?; // create and migrate the tenant database now
        Ok(t)
    }

    /// Turn on one more module (demo clinics made before it existed).
    pub async fn add_module(&self, t: &Tenant, module: &str) -> Result<Tenant> {
        if !t.has_module(module) {
            let c = self.control();
            sqlx::query(&c.sql("UPDATE tenants SET modules = ?, plan_modules = plan_modules || ? WHERE id = ?"))
                .bind(format!("{},{module}", t.modules))
                .bind(format!(",{module}"))
                .bind(&t.id)
                .execute(c.pool())
                .await?;
            self.forget(&t.id).await;
        }
        self.by_id(&t.id).await
    }

    pub async fn by_slug(&self, slug: &str) -> Result<Tenant> {
        sqlx::query_as(&self.control.sql(&format!("SELECT {TENANT_COLS} FROM tenants WHERE slug = ?")))
            .bind(slug)
            .fetch_optional(self.control.pool())
            .await?
            .ok_or(StoreError::NotFound)
    }

    pub async fn by_id(&self, id: &str) -> Result<Tenant> {
        sqlx::query_as(&self.control.sql(&format!("SELECT {TENANT_COLS} FROM tenants WHERE id = ?")))
            .bind(id)
            .fetch_optional(self.control.pool())
            .await?
            .ok_or(StoreError::NotFound)
    }

    pub async fn all_active(&self) -> Result<Vec<Tenant>> {
        Ok(sqlx::query_as(&format!("SELECT {TENANT_COLS} FROM tenants WHERE status = 'active'")).fetch_all(self.control.pool()).await?)
    }

    /// A fresh connection to where the company's data lives (no pool cache, no migrations).
    pub(crate) async fn open(&self, t: &Tenant) -> Result<Db> {
        if t.database_kind == "shared" {
            let shared = self.places.shared.as_deref().ok_or_else(|| StoreError::Invalid("The common database is not set up (SHARED_DATABASE_URL)".into()))?;
            let schema = t.schema_name.as_deref().ok_or_else(|| StoreError::Invalid("Company has no schema".into()))?;
            return Db::connect_in_schema(shared, schema, &self.device_id).await;
        }
        let url = self.sealer.open(&t.database_url_sealed)?;
        Db::connect(&url, &self.device_id).await
    }

    /// Close and forget the company's pool (before a move, or after its database changed).
    pub async fn forget(&self, tenant_id: &str) {
        if let Ok(mut m) = self.down.lock() {
            m.remove(tenant_id);
        }
        if let Some(db) = self.pools.write().await.remove(tenant_id) {
            db.close().await;
        }
    }

    /// The tenant's database, connected and migrated on first use.
    pub async fn db(&self, t: &Tenant) -> Result<Db> {
        if t.status == "moving" {
            return Err(StoreError::Conflict("This clinic's data is being moved. Try again in a minute.".into()));
        }
        if let Some(db) = self.pools.read().await.get(&t.id) {
            return Ok(db.clone());
        }
        let gate = self.opening.lock().map(|mut m| m.entry(t.id.clone()).or_default().clone()).unwrap_or_default();
        let _one = gate.lock().await;
        if let Some(db) = self.pools.read().await.get(&t.id) {
            return Ok(db.clone());
        }
        let down = |m: &HashMap<String, i64>| m.get(&t.id).is_some_and(|at| now_ms() - at < DOWN_FOR_MS);
        if self.down.lock().is_ok_and(|m| down(&m)) {
            return Err(StoreError::Remote("This clinic's database does not answer. Try again in a minute.".into()));
        }
        let opened = async {
            let db = self.open(t).await?;
            db.migrate_tenant().await?;
            Ok::<_, StoreError>(db)
        };
        match opened.await {
            Ok(db) => {
                self.pools.write().await.insert(t.id.clone(), db.clone());
                Ok(db)
            }
            Err(e) => {
                if let Ok(mut m) = self.down.lock() {
                    m.insert(t.id.clone(), now_ms());
                }
                Err(e)
            }
        }
    }

    /// A clinic PC takes over what the company may use, as set in ClinicFlow online. True when it changed.
    pub async fn follow_modules(&self, t: &Tenant, modules: &str) -> Result<bool> {
        if t.modules == modules || modules.trim().is_empty() {
            return Ok(false);
        }
        let c = &self.control;
        sqlx::query(&c.sql("UPDATE tenants SET modules = ?, plan_modules = ? WHERE id = ?")).bind(modules).bind(modules).bind(&t.id).execute(c.pool()).await?;
        Ok(true)
    }

    /// Which tenant owns this WhatsApp number (webhook routing).
    pub async fn wa_tenant(&self, phone_number_id: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(&self.control.sql("SELECT tenant_id FROM wa_directory WHERE phone_number_id = ?"))
            .bind(phone_number_id)
            .fetch_optional(self.control.pool())
            .await?)
    }

    /// True when the number or the business account is already connected to another tenant.
    pub async fn wa_taken_elsewhere(&self, tenant_id: &str, phone_number_id: &str, waba_id: &str) -> Result<bool> {
        let n: i64 = sqlx::query_scalar(&self.control.sql("SELECT COUNT(*) FROM wa_directory WHERE (phone_number_id = ? OR waba_id = ?) AND tenant_id <> ?"))
            .bind(phone_number_id)
            .bind(waba_id)
            .bind(tenant_id)
            .fetch_one(self.control.pool())
            .await?;
        Ok(n > 0)
    }

    pub async fn wa_register(&self, tenant_id: &str, phone_number_id: &str, waba_id: &str) -> Result<()> {
        sqlx::query(&self.control.sql("INSERT INTO wa_directory (phone_number_id, waba_id, tenant_id, created_at) VALUES (?, ?, ?, ?) ON CONFLICT (phone_number_id) DO UPDATE SET waba_id = excluded.waba_id, tenant_id = excluded.tenant_id"))
            .bind(phone_number_id)
            .bind(waba_id)
            .bind(tenant_id)
            .bind(now_ms())
            .execute(self.control.pool())
            .await?;
        Ok(())
    }

    pub async fn wa_unregister(&self, phone_number_id: &str) -> Result<()> {
        sqlx::query(&self.control.sql("DELETE FROM wa_directory WHERE phone_number_id = ?")).bind(phone_number_id).execute(self.control.pool()).await?;
        Ok(())
    }
}

/// ABDM (port step 9f): one callback address for every company.
impl Tenants {
    /// Keep the health facility ids a company uses. One that another company uses is refused.
    pub async fn abdm_register(&self, tenant_id: &str, environment: &str, facilities: &[String]) -> Result<()> {
        let mut tx = self.control.pool().begin().await?;
        sqlx::query(&self.control.sql("DELETE FROM abdm_facilities WHERE tenant_id = ?")).bind(tenant_id).execute(&mut *tx).await?;
        for f in facilities {
            let q = self
                .control
                .sql("INSERT INTO abdm_facilities (facility_id, tenant_id, environment, created_at) VALUES (?, ?, ?, ?) ON CONFLICT (facility_id) DO NOTHING");
            let r = sqlx::query(&q).bind(f).bind(tenant_id).bind(environment).bind(now_ms()).execute(&mut *tx).await?;
            if r.rows_affected() == 0 {
                return Err(StoreError::Conflict(format!("Facility id {f} is already used by another company")));
            }
        }
        Ok(tx.commit().await?)
    }

    /// Remember who asked, so the answer finds its company. Kept for a week.
    pub async fn abdm_asked(&self, request_id: &str, tenant_id: &str, environment: &str) -> Result<()> {
        let c = &self.control;
        sqlx::query(&c.sql("DELETE FROM abdm_requests WHERE created_at < ?")).bind(now_ms() - 7 * 86_400_000).execute(c.pool()).await?;
        let q = c.sql("INSERT INTO abdm_requests (request_id, tenant_id, environment, created_at) VALUES (?, ?, ?, ?)");
        sqlx::query(&q).bind(request_id).bind(tenant_id).bind(environment).bind(now_ms()).execute(c.pool()).await?;
        Ok(())
    }

    /// The company a callback is for, with the environment it must come from.
    pub async fn abdm_company(&self, facility: Option<&str>, answers: Option<&str>) -> Result<Option<(String, String)>> {
        let c = &self.control;
        for (q, v) in [
            ("SELECT tenant_id, environment FROM abdm_facilities WHERE facility_id = ?", facility),
            ("SELECT tenant_id, environment FROM abdm_requests WHERE request_id = ?", answers),
        ] {
            if let Some(v) = v
                && let Some(hit) = sqlx::query_as(&c.sql(q)).bind(v).fetch_optional(c.pool()).await?
            {
                return Ok(Some(hit));
            }
        }
        Ok(None)
    }
}

/// URL of a Postgres server's database `name` (same user, host and options as `server`).
pub fn postgres_database_url(server: &str, name: &str) -> String {
    let (base, query) = match server.split_once('?') {
        Some((b, q)) => (b, format!("?{q}")),
        None => (server, String::new()),
    };
    // postgres://user@host:port/db -> keep everything before the database name.
    let base = match base.find("://").map(|i| i + 3) {
        Some(start) => match base[start..].find('/') {
            Some(slash) => &base[..start + slash],
            None => base,
        },
        None => base,
    };
    format!("{base}/{name}{query}")
}

/// Creates database `name` (letters, digits, `_`) on the Postgres server at `server` when it is missing, and returns
/// its URL. Used for a tenant database on our own Postgres.
pub async fn create_postgres_database(server: &str, name: &str) -> Result<String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(StoreError::Invalid(format!("database name {name:?}: use a-z, 0-9 and _")));
    }
    let admin = Db::connect(server, "provision").await?;
    let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM pg_database WHERE datname = $1").bind(name).fetch_optional(admin.pool()).await?;
    if exists.is_none() {
        admin.pool().execute(format!("CREATE DATABASE {name}").as_str()).await?;
    }
    admin.pool().close().await;
    Ok(postgres_database_url(server, name))
}

#[cfg(test)]
mod tests {
    use super::postgres_database_url;

    #[test]
    fn database_urls() {
        assert_eq!(postgres_database_url("postgres://u:p@h:5432/postgres", "t1"), "postgres://u:p@h:5432/t1");
        assert_eq!(postgres_database_url("postgres://u@h/postgres?sslmode=require", "t1"), "postgres://u@h/t1?sslmode=require");
        assert_eq!(postgres_database_url("postgres://u@h:5432", "t1"), "postgres://u@h:5432/t1");
    }
}
