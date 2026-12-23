//! File storage accounts (doc 04 §2–3, port step 9d): where they are, how full, and in which order a new file tries them.
//! Talking to them is the API crate's job (`clinicflow_api::storage`).

use crate::{Db, Result, Sealer, StoreError, now_ms, platform};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};

/// An account that just failed is left alone this long.
const REST_MS: i64 = 5 * 60_000;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Account {
    pub id: String,
    pub tenant_id: Option<String>,
    pub tenant_name: Option<String>,
    pub label: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub key_id: String,
    #[serde(skip)]
    pub secret_sealed: String,
    pub priority: i64,
    pub cap_bytes: Option<i64>,
    pub used_bytes: i64,
    pub is_on: i64,
    pub last_error: Option<String>,
    pub failed_at: Option<i64>,
}

const COLS: &str = "SELECT s.id, s.tenant_id, t.name AS tenant_name, s.label, s.endpoint, s.region, s.bucket, s.prefix, s.key_id, s.secret_sealed, s.priority, s.cap_bytes, \
    s.used_bytes, s.is_on, s.last_error, s.failed_at FROM storage_accounts s LEFT JOIN tenants t ON t.id = s.tenant_id";

pub async fn list(control: &Db) -> Result<Vec<Account>> {
    Ok(sqlx::query_as(&format!("{COLS} ORDER BY CASE WHEN s.tenant_id IS NULL THEN 0 ELSE 1 END, t.name, s.priority, s.created_at"))
        .fetch_all(control.pool())
        .await?)
}

pub async fn get(control: &Db, id: &str) -> Result<Account> {
    sqlx::query_as(&control.sql(&format!("{COLS} WHERE s.id = ?"))).bind(id).fetch_optional(control.pool()).await?.ok_or(StoreError::NotFound)
}

/// The accounts a new file may go to, first choice first: the company's own, then the shared ones, by priority; not
/// switched off, not full (2 % kept free) and not failed in the last minutes.
pub fn order(all: &[Account], tenant_id: &str, size: i64, now: i64) -> Vec<Account> {
    let mut v: Vec<&Account> = all
        .iter()
        .filter(|a| a.is_on == 1 && a.tenant_id.as_deref().is_none_or(|t| t == tenant_id))
        .filter(|a| a.cap_bytes.is_none_or(|cap| a.used_bytes + size <= cap - cap / 50))
        .filter(|a| a.failed_at.is_none_or(|f| now - f >= REST_MS))
        .collect();
    v.sort_by_key(|a| (a.tenant_id.is_none(), a.priority));
    v.into_iter().cloned().collect()
}

#[derive(Debug, Clone, Deserialize)]
pub struct AccountIn {
    /// The company it is for; none: every company.
    #[serde(default)]
    pub tenant_id: Option<String>,
    pub label: String,
    pub endpoint: String,
    #[serde(default)]
    pub region: String,
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    pub key_id: String,
    /// Empty when changing an account: the saved one is kept.
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub cap_bytes: Option<i64>,
}

fn check(a: &AccountIn) -> Result<AccountIn> {
    let bad = |m: &str| Err(StoreError::Invalid(m.into()));
    let t = |s: &str| s.trim().to_owned();
    let c = AccountIn {
        tenant_id: a.tenant_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from),
        label: t(&a.label),
        endpoint: t(&a.endpoint).trim_end_matches('/').to_owned(),
        region: Some(t(&a.region)).filter(|r| !r.is_empty()).unwrap_or_else(|| "auto".into()),
        bucket: t(&a.bucket),
        prefix: t(&a.prefix).trim_matches('/').to_owned(),
        key_id: t(&a.key_id),
        secret: t(&a.secret),
        priority: a.priority.clamp(1, 999),
        cap_bytes: a.cap_bytes.filter(|c| *c > 0),
    };
    if c.label.is_empty() || c.bucket.is_empty() || c.key_id.is_empty() {
        return bad("Fill in the name, bucket and access key");
    }
    let host =
        c.endpoint.strip_prefix("https://").or_else(|| c.endpoint.strip_prefix("http://127.0.0.1")).or_else(|| c.endpoint.strip_prefix("http://localhost"));
    if host.is_none_or(|h| h.contains(['/', '?', '#', '@', ' '])) {
        return bad("The address looks like https://<account>.r2.cloudflarestorage.com, without the bucket");
    }
    let plain = |s: &str, more: &str| s.chars().all(|ch| ch.is_ascii_alphanumeric() || more.contains(ch));
    if !plain(&c.bucket, "-._") || !plain(&c.prefix, "-._/") || c.prefix.contains("..") || !plain(&c.region, "-") {
        return bad("The bucket, folder and region use only letters, numbers, dots and dashes");
    }
    Ok(c)
}

pub async fn save(control: &Db, sealer: &Sealer, id: Option<&str>, a: &AccountIn, admin_id: &str) -> Result<String> {
    let c = check(a)?;
    let id = match id {
        Some(id) => {
            let old = get(control, id).await?;
            // Files are found by these; moving an account under them would lose them.
            if old.used_bytes > 0 && (old.endpoint != c.endpoint || old.bucket != c.bucket || old.prefix != c.prefix || old.tenant_id != c.tenant_id) {
                return Err(StoreError::Conflict("Files are already kept there. Add a new account instead of changing its place.".into()));
            }
            let secret = if c.secret.is_empty() { old.secret_sealed } else { sealer.seal(&c.secret)? };
            sqlx::query(&control.sql(
                "UPDATE storage_accounts SET tenant_id = ?, label = ?, endpoint = ?, region = ?, bucket = ?, prefix = ?, key_id = ?, secret_sealed = ?, priority = ?, cap_bytes = ?, \
                 last_error = NULL, failed_at = NULL WHERE id = ?",
            ))
            .bind(&c.tenant_id)
            .bind(&c.label)
            .bind(&c.endpoint)
            .bind(&c.region)
            .bind(&c.bucket)
            .bind(&c.prefix)
            .bind(&c.key_id)
            .bind(secret)
            .bind(c.priority)
            .bind(c.cap_bytes)
            .bind(id)
            .execute(control.pool())
            .await?;
            id.to_owned()
        }
        None => {
            if c.secret.is_empty() {
                return Err(StoreError::Invalid("Fill in the secret key".into()));
            }
            let id = new_id();
            sqlx::query(&control.sql(
                "INSERT INTO storage_accounts (id, tenant_id, label, endpoint, region, bucket, prefix, key_id, secret_sealed, priority, cap_bytes, used_bytes, is_on, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 1, ?)",
            ))
            .bind(&id)
            .bind(&c.tenant_id)
            .bind(&c.label)
            .bind(&c.endpoint)
            .bind(&c.region)
            .bind(&c.bucket)
            .bind(&c.prefix)
            .bind(&c.key_id)
            .bind(sealer.seal(&c.secret)?)
            .bind(c.priority)
            .bind(c.cap_bytes)
            .bind(now_ms())
            .execute(control.pool())
            .await?;
            id
        }
    };
    platform::audit(control, Some(admin_id), "storage.save", c.tenant_id.as_deref(), &format!("{} · {}", c.label, c.bucket)).await?;
    Ok(id)
}

/// Stop or start using an account for new files. Files already there stay readable.
pub async fn switch(control: &Db, id: &str, on: bool, admin_id: &str) -> Result<()> {
    let a = get(control, id).await?;
    sqlx::query(&control.sql("UPDATE storage_accounts SET is_on = ?, last_error = NULL, failed_at = NULL WHERE id = ?"))
        .bind(i64::from(on))
        .bind(id)
        .execute(control.pool())
        .await?;
    platform::audit(control, Some(admin_id), if on { "storage.on" } else { "storage.off" }, a.tenant_id.as_deref(), &a.label).await
}

/// Forget an account that holds nothing.
pub async fn remove(control: &Db, id: &str, admin_id: &str) -> Result<()> {
    let a = get(control, id).await?;
    if a.used_bytes > 0 {
        return Err(StoreError::Conflict("Files are kept there. Switch it off instead: they stay readable.".into()));
    }
    sqlx::query(&control.sql("DELETE FROM storage_accounts WHERE id = ? AND used_bytes = 0")).bind(id).execute(control.pool()).await?;
    platform::audit(control, Some(admin_id), "storage.remove", a.tenant_id.as_deref(), &a.label).await
}

/// A file was put (positive) or taken away (negative).
pub async fn used(control: &Db, id: &str, bytes: i64) -> Result<()> {
    sqlx::query(&control.sql("UPDATE storage_accounts SET used_bytes = used_bytes + ?, last_error = NULL, failed_at = NULL WHERE id = ?"))
        .bind(bytes)
        .bind(id)
        .execute(control.pool())
        .await?;
    Ok(())
}

pub async fn failed(control: &Db, id: &str, error: &str) -> Result<()> {
    let error: String = error.chars().take(300).collect();
    sqlx::query(&control.sql("UPDATE storage_accounts SET last_error = ?, failed_at = ? WHERE id = ?"))
        .bind(error)
        .bind(now_ms())
        .bind(id)
        .execute(control.pool())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(id: &str, tenant: Option<&str>, priority: i64) -> Account {
        Account {
            id: id.into(),
            tenant_id: tenant.map(String::from),
            tenant_name: None,
            label: id.into(),
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            prefix: String::new(),
            key_id: String::new(),
            secret_sealed: String::new(),
            priority,
            cap_bytes: None,
            used_bytes: 0,
            is_on: 1,
            last_error: None,
            failed_at: None,
        }
    }

    #[test]
    fn files_try_accounts_in_order() {
        let now = 10_000_000;
        let ids = |v: Vec<Account>| v.into_iter().map(|a| a.id).collect::<Vec<_>>();
        let mut all = vec![a("r2-2", None, 2), a("r2-1", None, 1), a("own", Some("t1"), 9), a("theirs", Some("t2"), 1)];
        assert_eq!(ids(order(&all, "t1", 5, now)), ["own", "r2-1", "r2-2"]);
        assert_eq!(ids(order(&all, "t3", 5, now)), ["r2-1", "r2-2"], "never another company's");
        all[1].cap_bytes = Some(1_000);
        all[1].used_bytes = 975;
        assert_eq!(ids(order(&all, "t3", 5, now)), ["r2-1", "r2-2"]);
        assert_eq!(ids(order(&all, "t3", 6, now)), ["r2-2"], "full at 98 %");
        all[0].failed_at = Some(now - 1_000);
        assert!(order(&all, "t3", 6, now).is_empty());
        all[0].failed_at = Some(now - REST_MS);
        assert_eq!(ids(order(&all, "t3", 6, now)), ["r2-2"], "tried again after a rest");
        all[0].is_on = 0;
        assert!(order(&all, "t3", 6, now).is_empty());
    }

    #[test]
    fn addresses_are_checked() {
        let ok = AccountIn {
            tenant_id: None,
            label: "R2".into(),
            endpoint: " https://abc.r2.cloudflarestorage.com/ ".into(),
            region: String::new(),
            bucket: "files".into(),
            prefix: "/cf/".into(),
            key_id: "k".into(),
            secret: "s".into(),
            priority: 0,
            cap_bytes: Some(0),
        };
        let c = check(&ok).unwrap();
        assert_eq!(
            (c.endpoint.as_str(), c.region.as_str(), c.prefix.as_str(), c.priority, c.cap_bytes),
            ("https://abc.r2.cloudflarestorage.com", "auto", "cf", 1, None)
        );
        for e in ["http://example.com", "https://a.com/bucket", "https://user@a.com", "ftp://a", ""] {
            assert!(check(&AccountIn { endpoint: e.into(), ..ok.clone() }).is_err(), "{e}");
        }
        assert!(check(&AccountIn { prefix: "a/../b".into(), ..ok.clone() }).is_err());
        assert!(check(&AccountIn { bucket: "a b".into(), ..ok }).is_err());
    }
}
