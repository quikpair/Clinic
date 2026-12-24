//! Settings › Services and prices (today's `services` and `service_prices`, port step 9i; mock-up
//! docs/mockups/prices-fees-activity.html). Lab tests and scans have their own lists. Bills already made keep their price.

use super::admin::Scope;
use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClinicPrice {
    pub clinic_id: String,
    /// None: the same price as everywhere.
    pub price: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub category: String,
    pub price: i64,
    pub tax_rate: i64,
    pub hsn_sac: Option<String>,
    pub doctor_fee: bool,
    pub is_active: bool,
    /// The consultation itself: it cannot be stopped.
    pub fixed: bool,
    pub clinics: Vec<ClinicPrice>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ItemIn {
    pub name: String,
    #[serde(default)]
    pub category: String,
    pub price: i64,
    #[serde(default)]
    pub tax_rate: i64,
    #[serde(default)]
    pub hsn_sac: Option<String>,
    #[serde(default)]
    pub doctor_fee: bool,
    #[serde(default = "yes")]
    pub is_active: bool,
    #[serde(default)]
    pub clinics: Vec<ClinicPrice>,
}

fn yes() -> bool {
    true
}

const CONSULT: &str = "CONSULT";
const GST: [i64; 5] = [0, 5, 12, 18, 28];

fn bad(m: impl Into<String>) -> StoreError {
    StoreError::Invalid(m.into())
}

pub async fn list(db: &Db) -> Result<Vec<Item>> {
    type Row = (String, String, String, String, i64, i64, Option<String>, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, code, name, category, default_price, tax_rate, hsn_sac, is_practitioner_fee, is_active FROM services \
         WHERE module NOT IN ('laboratory', 'radiology') AND deleted_at IS NULL ORDER BY is_active DESC, category, name",
    )
    .fetch_all(db.pool())
    .await?;
    let prices: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT service_id, clinic_id, price FROM service_prices WHERE is_active = 1 AND deleted_at IS NULL").fetch_all(db.pool()).await?;
    Ok(rows
        .into_iter()
        .map(|(id, code, name, category, price, tax_rate, hsn_sac, fee, active)| Item {
            clinics: prices.iter().filter(|p| p.0 == id).map(|p| ClinicPrice { clinic_id: p.1.clone(), price: Some(p.2) }).collect(),
            fixed: code == CONSULT,
            doctor_fee: fee == 1,
            is_active: active == 1,
            id,
            name,
            category,
            price,
            tax_rate,
            hsn_sac,
        })
        .collect())
}

/// Add (`id` None) or change a service. A clinic's administrator changes only what their own clinics charge.
pub async fn save(tx: &mut Tx, scope: &Scope, id: Option<&str>, s: &ItemIn) -> Result<String> {
    let id = if scope.company_admin { service(tx, id, s).await? } else { id.ok_or_else(|| bad("Only a company admin can add a service"))?.to_owned() };
    for c in s.clinics.iter().filter(|c| scope.clinic(&c.clinic_id)) {
        if c.price.is_some_and(|p| p < 0) {
            return Err(bad("The price is below zero"));
        }
        let known: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM clinics WHERE id = ? AND deleted_at IS NULL"))
            .bind(&c.clinic_id)
            .fetch_one(&mut *tx.tx)
            .await?;
        if known == 0 {
            return Err(StoreError::NotFound);
        }
        let old: Option<(String, i64, i64)> = sqlx::query_as(&tx.sql("SELECT id, price, is_active FROM service_prices WHERE service_id = ? AND clinic_id = ?"))
            .bind(&id)
            .bind(&c.clinic_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
        match (old, c.price) {
            (None, None) => {}
            (Some((_, was, 1)), Some(p)) if was == p => {}
            (Some((_, _, 0)), None) => {}
            (Some((row, _, _)), Some(p)) => {
                update(tx, "service_prices", &row, &[("price", V::N(Some(p))), ("is_active", V::N(Some(1))), ("deleted_at", V::N(None))]).await?
            }
            (Some((row, _, _)), None) => update(tx, "service_prices", &row, &[("is_active", V::N(Some(0)))]).await?,
            (None, Some(p)) => {
                let cols = [("service_id", V::T(Some(&id))), ("clinic_id", V::T(Some(&c.clinic_id))), ("price", V::N(Some(p))), ("is_active", V::N(Some(1)))];
                insert(tx, "service_prices", &new_id(), &cols).await?
            }
        }
    }
    Ok(id)
}

async fn service(tx: &mut Tx, id: Option<&str>, s: &ItemIn) -> Result<String> {
    let name = s.name.trim();
    if name.is_empty() {
        return Err(bad("Give the service a name"));
    }
    if s.price < 0 {
        return Err(bad("The price is below zero"));
    }
    if !GST.contains(&s.tax_rate) {
        return Err(bad("GST is 0, 5, 12, 18 or 28 %"));
    }
    let same: i64 =
        sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM services WHERE LOWER(name) = LOWER(?) AND id <> ? AND deleted_at IS NULL"))
            .bind(name)
            .bind(id.unwrap_or(""))
            .fetch_one(&mut *tx.tx)
            .await?;
    if same > 0 {
        return Err(StoreError::Conflict(format!("There is already a service called {name}")));
    }
    let category = Some(s.category.trim()).filter(|c| !c.is_empty()).unwrap_or("Other");
    let hsn = s.hsn_sac.as_deref().map(str::trim).filter(|h| !h.is_empty());
    let cols = |active: bool| {
        [
            ("name", V::T(Some(name))),
            ("category", V::T(Some(category))),
            ("default_price", V::N(Some(s.price))),
            ("tax_rate", V::N(Some(s.tax_rate))),
            ("hsn_sac", V::T(hsn)),
            ("is_practitioner_fee", V::N(Some(i64::from(s.doctor_fee)))),
            ("is_active", V::N(Some(i64::from(active)))),
        ]
    };
    let Some(id) = id else {
        let id = new_id();
        let code = name.chars().filter(char::is_ascii_alphanumeric).take(8).collect::<String>().to_uppercase() + &id[id.len() - 4..].to_uppercase();
        let mut c = cols(true).to_vec();
        c.extend([("code", V::T(Some(code.as_str()))), ("module", V::T(Some("billing")))]);
        insert(tx, "services", &id, &c).await?;
        return Ok(id);
    };
    let row: Option<(String, String)> =
        sqlx::query_as(&tx.sql("SELECT code, module FROM services WHERE id = ? AND deleted_at IS NULL")).bind(id).fetch_optional(&mut *tx.tx).await?;
    let (code, module) = row.ok_or(StoreError::NotFound)?;
    if matches!(module.as_str(), "laboratory" | "radiology") {
        return Err(bad("Lab tests and scans are changed in their own lists"));
    }
    if !s.is_active {
        if code == CONSULT {
            return Err(bad("The consultation cannot be stopped"));
        }
        let used: Option<String> = sqlx::query_scalar(&tx.sql(
            "SELECT p.name FROM health_package_items i JOIN health_packages p ON p.id = i.package_id \
             WHERE i.service_id = ? AND i.deleted_at IS NULL AND p.is_active = 1 AND p.deleted_at IS NULL ORDER BY p.name LIMIT 1",
        ))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        if let Some(p) = used {
            return Err(StoreError::Conflict(format!("It is in the package {p}. Take it out there first.")));
        }
    }
    update(tx, "services", id, &cols(s.is_active)).await?;
    Ok(id.to_owned())
}
