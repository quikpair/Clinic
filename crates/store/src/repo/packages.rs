//! Health packages (today's `health_packages`; mock-up packages-and-approvals.html, port step 7d): services billed
//! together at one price. Billing one writes a line per service, the price shared by list price.

use super::billing::LineIn;
use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::billing::{Line, split_price};
use clinicflow_domain::{Paise, new_id};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Item {
    pub service_id: String,
    pub name: String,
    pub list_price: i64,
    pub tax_rate: i64,
    pub quantity: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub price: i64,
    pub is_active: bool,
    /// What the services would cost on their own.
    pub list_total: i64,
    pub items: Vec<Item>,
    /// Where it is offered; empty: every clinic.
    pub clinic_ids: Vec<String>,
}

fn split(ids: Option<String>) -> Vec<String> {
    ids.unwrap_or_default().split(',').filter(|c| !c.is_empty()).map(str::to_owned).collect()
}

fn offered(ids: &[String], clinic: &str) -> bool {
    ids.is_empty() || ids.iter().any(|c| c == clinic)
}

async fn items(db: &Db, package_id: &str) -> Result<Vec<Item>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT i.service_id, s.name, s.default_price AS list_price, s.tax_rate, i.quantity FROM health_package_items i JOIN services s ON s.id = i.service_id \
         WHERE i.package_id = ? AND i.deleted_at IS NULL ORDER BY i.sort",
    ))
    .bind(package_id)
    .fetch_all(db.pool())
    .await?)
}

/// Every package, or for the counter of a clinic (`at`) the active ones offered there.
pub async fn list(db: &Db, at: Option<&str>) -> Result<Vec<Package>> {
    let rows: Vec<(String, String, i64, i64, Option<String>)> = sqlx::query_as(&db.sql(&format!(
        "SELECT id, name, price, is_active, clinic_ids FROM health_packages WHERE deleted_at IS NULL{} ORDER BY is_active DESC, name",
        if at.is_some() { " AND is_active = 1" } else { "" }
    )))
    .fetch_all(db.pool())
    .await?;
    let mut v = Vec::new();
    for (id, name, price, active, clinics) in rows {
        let clinic_ids = split(clinics);
        if at.is_some_and(|c| !offered(&clinic_ids, c)) {
            continue;
        }
        let items = items(db, &id).await?;
        let list_total = items.iter().map(|i| i.list_price * i.quantity).sum();
        v.push(Package { id, name, price, is_active: active == 1, list_total, items, clinic_ids });
    }
    Ok(v)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ItemIn {
    pub service_id: String,
    #[serde(default = "one")]
    pub quantity: i64,
}

fn one() -> i64 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct PackageIn {
    pub name: String,
    pub price: i64,
    pub items: Vec<ItemIn>,
    #[serde(default = "yes")]
    pub is_active: bool,
    /// Where it is offered (empty: every clinic); `None` leaves it as it is.
    #[serde(default)]
    pub clinic_ids: Option<Vec<String>>,
}

fn yes() -> bool {
    true
}

/// Add (`id` None) or change a package. Its services are replaced.
pub async fn save(tx: &mut Tx, id: Option<&str>, p: &PackageIn, user_id: &str) -> Result<String> {
    let name = p.name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("Give the package a name".into()));
    }
    if p.price <= 0 {
        return Err(StoreError::Invalid("Give the package price".into()));
    }
    if p.items.is_empty() {
        return Err(StoreError::Invalid("Add the services in the package".into()));
    }
    for i in &p.items {
        if i.quantity < 1 {
            return Err(StoreError::Invalid("Quantity must be at least 1".into()));
        }
        let ok: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM services WHERE id = ? AND is_active = 1 AND deleted_at IS NULL"))
            .bind(&i.service_id)
            .fetch_one(&mut *tx.tx)
            .await?;
        if ok == 0 {
            return Err(StoreError::Invalid("A service in the package is not offered any more".into()));
        }
    }
    let same: i64 =
        sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM health_packages WHERE LOWER(name) = LOWER(?) AND id <> ? AND deleted_at IS NULL"))
            .bind(name)
            .bind(id.unwrap_or(""))
            .fetch_one(&mut *tx.tx)
            .await?;
    if same > 0 {
        return Err(StoreError::Conflict(format!("There is already a package called {name}")));
    }
    for c in p.clinic_ids.iter().flatten() {
        let ok: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM clinics WHERE id = ? AND deleted_at IS NULL"))
            .bind(c)
            .fetch_one(&mut *tx.tx)
            .await?;
        if ok == 0 {
            return Err(StoreError::Invalid("Choose the clinics from the list".into()));
        }
    }
    let clinics = p.clinic_ids.as_ref().map(|c| c.join(","));
    let active = Some(i64::from(p.is_active));
    let id = match id {
        Some(id) => {
            update(tx, "health_packages", id, &[("name", V::T(Some(name))), ("price", V::N(Some(p.price))), ("is_active", V::N(active))]).await?;
            let old: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM health_package_items WHERE package_id = ? AND deleted_at IS NULL"))
                .bind(id)
                .fetch_all(&mut *tx.tx)
                .await?;
            for o in old {
                update(tx, "health_package_items", &o, &[("deleted_at", V::N(Some(now_ms())))]).await?;
            }
            id.to_owned()
        }
        None => {
            let id = new_id();
            insert(
                tx,
                "health_packages",
                &id,
                &[("name", V::T(Some(name))), ("price", V::N(Some(p.price))), ("is_active", V::N(active)), ("created_by", V::T(Some(user_id)))],
            )
            .await?;
            id
        }
    };
    if let Some(c) = &clinics {
        update(tx, "health_packages", &id, &[("clinic_ids", V::T(Some(c.as_str()).filter(|c| !c.is_empty())))]).await?;
    }
    for (n, i) in p.items.iter().enumerate() {
        insert(
            tx,
            "health_package_items",
            &new_id(),
            &[("package_id", V::T(Some(&id))), ("service_id", V::T(Some(&i.service_id))), ("quantity", V::N(Some(i.quantity))), ("sort", V::N(Some(n as i64)))],
        )
        .await?;
    }
    Ok(id)
}

/// The bill a package was sold on.
pub(crate) struct Billed<'a> {
    pub name: &'a str,
    pub patient_id: &'a str,
    pub encounter_id: Option<&'a str>,
    pub invoice_id: &'a str,
    pub user_id: &'a str,
}

/// Send a billed package's lab tests and scans to their desks, already on this bill.
pub(crate) async fn order_work(tx: &mut Tx, package_id: &str, clinic_id: &str, b: Billed<'_>) -> Result<()> {
    let name: String = sqlx::query_scalar(&tx.sql("SELECT name FROM health_packages WHERE id = ?")).bind(package_id).fetch_one(&mut *tx.tx).await?;
    let services: Vec<String> =
        sqlx::query_scalar(&tx.sql("SELECT service_id FROM health_package_items WHERE package_id = ? AND deleted_at IS NULL ORDER BY sort"))
            .bind(package_id)
            .fetch_all(&mut *tx.tx)
            .await?;
    let b = Billed { name: &name, ..b };
    super::lab::order_from_package(tx, &services, clinic_id, &b).await?;
    super::radiology::order_from_package(tx, &services, clinic_id, &b).await
}

/// The bill lines for one package: one per service, the price shared by list price.
pub(crate) async fn lines(tx: &mut Tx, package_id: &str, clinic: &str, practitioner_id: Option<&str>) -> Result<Vec<LineIn>> {
    let q = tx.sql("SELECT name, price, clinic_ids FROM health_packages WHERE id = ? AND is_active = 1 AND deleted_at IS NULL");
    let row: Option<(String, i64, Option<String>)> = sqlx::query_as(&q).bind(package_id).fetch_optional(&mut *tx.tx).await?;
    let (name, price, clinics) = row.ok_or_else(|| StoreError::Invalid("That package is not offered any more".into()))?;
    if !offered(&split(clinics), clinic) {
        return Err(StoreError::Invalid(format!("{name} is not offered at this clinic")));
    }
    let items: Vec<Item> = sqlx::query_as(&tx.sql(
        "SELECT i.service_id, s.name, s.default_price AS list_price, s.tax_rate, i.quantity FROM health_package_items i JOIN services s ON s.id = i.service_id \
         WHERE i.package_id = ? AND i.deleted_at IS NULL ORDER BY i.sort",
    ))
    .bind(package_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let weights: Vec<i64> = items.iter().map(|i| i.list_price * i.quantity).collect();
    let shares = split_price(price, &weights);
    Ok(items
        .into_iter()
        .zip(shares)
        .map(|(i, share)| {
            let (qty, unit, label) = if share % i.quantity == 0 {
                (i.quantity, share / i.quantity, format!("{} — {name}", i.name))
            } else {
                (1, share, format!("{} × {} — {name}", i.name, i.quantity))
            };
            LineIn {
                line: Line { name: label, unit_price: Paise(unit), qty, gst_pct: i.tax_rate, price_includes_gst: false },
                service_id: Some(i.service_id),
                medicine_id: None,
                batch_id: None,
                practitioner_id: practitioner_id.map(String::from),
                health_package_id: Some(package_id.to_owned()),
            }
        })
        .collect())
}
