//! Reports (port step 9a): `/reports/summary` and `/reports/tables/{kind}` for a period of up to a year.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::get;
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::reports::{self, Period};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new().route("/reports/clinics", get(clinics)).route("/reports/summary", get(summary)).route("/reports/tables/{kind}", get(table))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

#[derive(Deserialize)]
struct Q {
    from: String,
    to: String,
    clinic: Option<String>,
}

async fn period(a: &Auth, q: &Q) -> Result<Period, ApiError> {
    Ok(Period::new(&q.from, &q.to, q.clinic.as_deref(), &reports::clinics_of(&a.db, &a.user.id).await?)?)
}

/// Pharmacy managers see the pharmacy's own reports; everything else needs "See reports and trends".
fn may(a: &Auth, kind: &str) -> Result<(), ApiError> {
    match kind {
        "medicines" | "purchases" | "returns" | "corrections" | "suppliers" => {
            a.module("pharmacy")?;
            a.require(Permission::PharmacySuppliers).or_else(|_| a.require(Permission::ReportsView))
        }
        "services" | "gst" | "discounts" => {
            a.module("billing")?;
            a.require(Permission::ReportsView)
        }
        "feedback" => {
            a.module("patient_portal").or_else(|_| a.module("whatsapp"))?;
            a.require(Permission::ReportsView)
        }
        _ => a.require(Permission::ReportsView),
    }
}

async fn clinics(a: Auth) -> ApiResult<Json<Value>> {
    a.require(Permission::ReportsView).or_else(|_| a.require(Permission::PharmacySuppliers))?;
    ok(reports::clinics(&a.db, &reports::clinics_of(&a.db, &a.user.id).await?).await?)
}

async fn summary(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    may(&a, "summary")?;
    ok(reports::summary(&a.db, &period(&a, &q).await?).await?)
}

async fn table(a: Auth, Path(kind): Path<String>, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    may(&a, &kind)?;
    ok(reports::table(&a.db, &kind, &period(&a, &q).await?).await?)
}
