//! Control plane: tenants and their databases (one database per tenant, decision D-3), and the WhatsApp number
//! directory that routes webhooks to the right tenant.

use crate::{Db, Result, Sealer, StoreError, now_ms};
use serde::Serialize;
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
    pub status: String,
}

impl Tenant {
    pub fn has_module(&self, m: &str) -> bool {
        self.modules.split(',').any(|x| x.trim() == m)
    }
}

/// Opens each tenant's database on first use and keeps the pool.
#[derive(Clone)]
pub struct Tenants {
    control: Db,
    sealer: Sealer,
    device_id: Arc<str>,
    pools: Arc<RwLock<HashMap<String, Db>>>,
}

impl Tenants {
    pub fn new(control: Db, sealer: Sealer) -> Tenants {
        let device_id = control.device_id().into();
        Tenants { control, sealer, device_id, pools: Default::default() }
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
        sqlx::query(&self.control.sql("INSERT INTO tenants (id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status, created_at) VALUES (?, ?, ?, ?, ?, ?, 'active', ?)"))
            .bind(&id)
            .bind(slug)
            .bind(name)
            .bind(sealed)
            .bind(modules)
            .bind(wa_limit)
            .bind(now_ms())
            .execute(self.control.pool())
            .await?;
        let t = self.by_id(&id).await?;
        self.db(&t).await?; // create and migrate the tenant database now
        Ok(t)
    }

    pub async fn by_slug(&self, slug: &str) -> Result<Tenant> {
        sqlx::query_as(&self.control.sql("SELECT id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status FROM tenants WHERE slug = ?"))
            .bind(slug)
            .fetch_optional(self.control.pool())
            .await?
            .ok_or(StoreError::NotFound)
    }

    pub async fn by_id(&self, id: &str) -> Result<Tenant> {
        sqlx::query_as(&self.control.sql("SELECT id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status FROM tenants WHERE id = ?"))
            .bind(id)
            .fetch_optional(self.control.pool())
            .await?
            .ok_or(StoreError::NotFound)
    }

    pub async fn all_active(&self) -> Result<Vec<Tenant>> {
        Ok(sqlx::query_as("SELECT id, slug, name, database_url_sealed, modules, whatsapp_numbers_limit, status FROM tenants WHERE status = 'active'")
            .fetch_all(self.control.pool())
            .await?)
    }

    /// The tenant's database, connected and migrated on first use.
    pub async fn db(&self, t: &Tenant) -> Result<Db> {
        if let Some(db) = self.pools.read().await.get(&t.id) {
            return Ok(db.clone());
        }
        let mut pools = self.pools.write().await;
        if let Some(db) = pools.get(&t.id) {
            return Ok(db.clone());
        }
        let url = self.sealer.open(&t.database_url_sealed)?;
        let db = Db::connect(&url, &self.device_id).await?;
        db.migrate_tenant().await?;
        pools.insert(t.id.clone(), db.clone());
        Ok(db)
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
