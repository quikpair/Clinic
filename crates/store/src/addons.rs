//! Plan add-ons: a company's plan plus a little more (mock-up tasks-kiosk-portal-operations.html). One add-on raises
//! one limit or turns one module on. It starts at once and is on the next monthly bill; a removed one stays until the
//! paid month ends.

use crate::plans::{self, Limits};
use crate::platform::audit;
use crate::tenants::{Tenant, Tenants};
use crate::{Db, Result, StoreError, now_ms};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Addon {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub price: i64,
    /// `clinics`, `staff`… or `module:pharmacy`.
    pub gives: String,
    #[serde(default)]
    pub amount: i64,
    #[serde(default)]
    pub is_active: i64,
    /// How many companies have it.
    #[serde(default)]
    pub companies: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, sqlx::FromRow)]
pub struct CompanyAddon {
    pub id: String,
    pub addon_id: String,
    pub name: String,
    pub price: i64,
    pub gives: String,
    pub amount: i64,
    pub quantity: i64,
    pub ends_on: Option<String>,
}

pub const LIMITS: [&str; 7] = ["clinics", "doctors", "staff", "screens", "whatsapp", "patients", "bookings"];

fn module(gives: &str) -> Option<&str> {
    gives.strip_prefix("module:")
}

pub async fn list(c: &Db) -> Result<Vec<Addon>> {
    Ok(sqlx::query_as(
        "SELECT a.id, a.name, a.price, a.gives, a.amount, a.is_active, CAST((SELECT COUNT(*) FROM company_addons x WHERE x.addon_id = a.id) AS BIGINT) AS companies \
         FROM addons a ORDER BY a.name, a.id",
    )
    .fetch_all(c.pool())
    .await?)
}

/// `gives` must be a limit or a known module; the API checks the module's name.
pub async fn save(c: &Db, id: Option<&str>, a: &Addon, admin: &str) -> Result<String> {
    let name = a.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(StoreError::Invalid("Name the add-on".into()));
    }
    if !(1..=1_000_000_000).contains(&a.price) {
        return Err(StoreError::Invalid("Check the price".into()));
    }
    let amount = match module(&a.gives) {
        Some(_) => 1,
        None if !LIMITS.contains(&a.gives.as_str()) => return Err(StoreError::Invalid("Choose what it adds".into())),
        None if !(1..=1_000_000).contains(&a.amount) => return Err(StoreError::Invalid("Type how many it adds".into())),
        None => a.amount,
    };
    let all = list(c).await?;
    if all.iter().any(|x| Some(x.id.as_str()) != id && x.name.eq_ignore_ascii_case(name)) {
        return Err(StoreError::Conflict(format!("There is already an add-on called {name}")));
    }
    let new = id.is_none();
    let id = id.map(str::to_owned).unwrap_or_else(clinicflow_domain::new_id);
    let q = c.sql(if new {
        "INSERT INTO addons (name, price, gives, amount, is_active, updated_at, id) VALUES (?, ?, ?, ?, ?, ?, ?)"
    } else {
        "UPDATE addons SET name = ?, price = ?, gives = ?, amount = ?, is_active = ?, updated_at = ? WHERE id = ?"
    });
    let done = sqlx::query(&q)
        .bind(name)
        .bind(a.price)
        .bind(&a.gives)
        .bind(amount)
        .bind(i64::from(a.is_active != 0))
        .bind(now_ms())
        .bind(&id)
        .execute(c.pool())
        .await?;
    if done.rows_affected() == 0 {
        return Err(StoreError::NotFound);
    }
    audit(c, Some(admin), "addon.save", None, name).await?;
    Ok(id)
}

pub async fn of(c: &Db, tenant: &str) -> Result<Vec<CompanyAddon>> {
    Ok(sqlx::query_as(
        &c.sql("SELECT id, addon_id, name, price, gives, amount, quantity, ends_on FROM company_addons WHERE tenant_id = ? ORDER BY created_at, id"),
    )
    .bind(tenant)
    .fetch_all(c.pool())
    .await?)
}

pub fn monthly(list: &[CompanyAddon]) -> i64 {
    list.iter().map(|a| a.price * a.quantity).sum()
}

/// "Extra clinic × 2"
pub fn words(a: &CompanyAddon) -> String {
    if a.quantity > 1 { format!("{} × {}", a.name, a.quantity) } else { a.name.clone() }
}

/// The plan's limits with the add-ons on top. No limit stays no limit.
pub fn raised(l: &Limits, list: &[CompanyAddon]) -> Limits {
    let more = |max: Option<i64>, key: &str| max.map(|m| m + list.iter().filter(|a| a.gives == key).map(|a| a.amount * a.quantity).sum::<i64>());
    Limits {
        clinics: more(l.clinics, "clinics"),
        doctors: more(l.doctors, "doctors"),
        staff: more(l.staff, "staff"),
        screens: more(l.screens, "screens"),
        whatsapp: more(l.whatsapp, "whatsapp"),
        patients: more(l.patients, "patients"),
        bookings: more(l.bookings, "bookings"),
    }
}

/// The plan's modules and those of the add-ons, each once.
fn modules(plan: &str, list: &[CompanyAddon]) -> String {
    let mut all: Vec<&str> = plan.split(',').filter(|m| !m.is_empty()).collect();
    for m in list.iter().filter_map(|a| module(&a.gives)) {
        if !all.contains(&m) {
            all.push(m);
        }
    }
    all.join(",")
}

/// Write what the company may use now: after a change of plan or of add-ons.
pub(crate) async fn settle(c: &Db, t: &Tenant, plan_modules: &str, limits: &Limits) -> Result<()> {
    let mine = of(c, &t.id).await?;
    sqlx::query(&c.sql("UPDATE tenants SET modules = ?, plan_modules = ?, whatsapp_numbers_limit = ? WHERE id = ?"))
        .bind(modules(plan_modules, &mine))
        .bind(plan_modules)
        .bind(raised(limits, &mine).whatsapp.unwrap_or(50))
        .bind(&t.id)
        .execute(c.pool())
        .await?;
    Ok(())
}

/// Super admin › Company › Plan › Add an add-on. More of one it has adds to its quantity, at the price it agreed to.
pub async fn add(tenants: &Tenants, id: &str, addon: &str, quantity: i64, admin: &str) -> Result<()> {
    let c = tenants.control();
    let t = tenants.by_id(id).await?;
    let plan = plans::of(c, &t).await?.plan.ok_or_else(|| StoreError::Invalid("Put the company on a plan first".into()))?;
    let a = list(c).await?.into_iter().find(|a| a.id == addon && a.is_active == 1).ok_or(StoreError::NotFound)?;
    let what = module(&a.gives);
    if what.is_some_and(|m| plan.modules.split(',').any(|x| x == m)) {
        return Err(StoreError::Conflict("The company's plan already has this".into()));
    }
    let q = if what.is_some() { 1 } else { quantity };
    if !(1..=100).contains(&q) {
        return Err(StoreError::Invalid("Choose how many, 1 to 100".into()));
    }
    let had = of(c, id).await?.into_iter().find(|x| x.addon_id == addon);
    match &had {
        Some(h) => {
            if what.is_some() && h.ends_on.is_none() {
                return Err(StoreError::Conflict("The company already has this add-on".into()));
            }
            // One on its way out is taken back.
            let total = if h.ends_on.is_some() { q } else { h.quantity + q };
            if total > 100 {
                return Err(StoreError::Invalid("Choose how many, 1 to 100".into()));
            }
            sqlx::query(&c.sql("UPDATE company_addons SET quantity = ?, ends_on = NULL WHERE id = ?")).bind(total).bind(&h.id).execute(c.pool()).await?;
        }
        None => {
            sqlx::query(&c.sql(
                "INSERT INTO company_addons (id, tenant_id, addon_id, name, price, gives, amount, quantity, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT DO NOTHING",
            ))
            .bind(clinicflow_domain::new_id())
            .bind(id)
            .bind(&a.id)
            .bind(&a.name)
            .bind(a.price)
            .bind(&a.gives)
            .bind(a.amount)
            .bind(q)
            .bind(now_ms())
            .execute(c.pool())
            .await?;
        }
    }
    settle(c, &t, &plan.modules, &plan.limits).await?;
    audit(c, Some(admin), "addon.add", Some(id), &format!("{} × {q}", a.name)).await
}

/// Paid until the month ends, so it stays until then.
pub async fn remove(tenants: &Tenants, id: &str, row: &str, admin: &str) -> Result<()> {
    let c = tenants.control();
    let t = tenants.by_id(id).await?;
    let a = of(c, id).await?.into_iter().find(|a| a.id == row).ok_or(StoreError::NotFound)?;
    if a.ends_on.is_some() {
        return Ok(());
    }
    let end = plans::of(c, &t).await?.period_end.ok_or(StoreError::NotFound)?;
    sqlx::query(&c.sql("UPDATE company_addons SET ends_on = ? WHERE id = ?")).bind(&end).bind(row).execute(c.pool()).await?;
    audit(c, Some(admin), "addon.remove", Some(id), &format!("{}, ends {end}", words(&a))).await
}

/// The month ended on `end`: what was removed goes now.
pub(crate) async fn end_month(c: &Db, t: &Tenant, plan: &plans::Agreed, end: &str) -> Result<()> {
    let gone = sqlx::query(&c.sql("DELETE FROM company_addons WHERE tenant_id = ? AND ends_on <= ?")).bind(&t.id).bind(end).execute(c.pool()).await?;
    if gone.rows_affected() > 0 {
        settle(c, t, &plan.modules, &plan.limits).await?;
    }
    Ok(())
}
