//! Cash drawers (mock-up docs/mockups/cash-and-payouts.html, port step 7c). Anyone who takes payments has their own
//! drawer; the accountant and admins see everyone's.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{cash, encounters};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/cash/drawer", get(current))
        .route("/cash/drawer/open", post(open))
        .route("/cash/drawer/spend", post(spend))
        .route("/cash/drawer/close", post(close))
        .route("/cash/drawers", get(day))
        .route("/cash/rule", get(rule).post(set_rule))
        .route("/cash/drawers/{id}", get(one))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

pub(crate) async fn clinic_of(a: &Auth) -> Result<String, ApiError> {
    match a.user.clinic_id.clone() {
        Some(c) => Ok(c),
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first")),
    }
}

async fn current(a: Auth) -> ApiResult<Json<Value>> {
    a.require(Permission::PaymentsCollect)?;
    ok(cash::current(&a.db, &a.user.id).await?)
}

#[derive(Deserialize)]
struct Float {
    #[serde(default)]
    float: i64,
}

async fn open(a: Auth, Json(b): Json<Float>) -> ApiResult<Json<Value>> {
    a.require(Permission::PaymentsCollect)?;
    let clinic = clinic_of(&a).await?;
    let mut tx = a.db.begin().await?;
    let id = cash::open(&mut tx, &a.user.id, &clinic, b.float).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn spend(a: Auth, Json(b): Json<cash::ExpenseIn>) -> ApiResult<Json<Value>> {
    a.require(Permission::PaymentsCollect)?;
    let mut tx = a.db.begin().await?;
    cash::spend(&mut tx, &a.user.id, &b).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn close(a: Auth, Json(b): Json<cash::CloseIn>) -> ApiResult<Json<Value>> {
    a.require(Permission::PaymentsCollect)?;
    let mut tx = a.db.begin().await?;
    let c = cash::close(&mut tx, &a.user.id, &b).await?;
    tx.commit().await?;
    ok(c)
}

#[derive(Deserialize)]
struct Day {
    #[serde(default)]
    day: Option<String>,
}

async fn day(a: Auth, Query(d): Query<Day>) -> ApiResult<Json<Value>> {
    a.require(Permission::CashViewAll)?;
    let day = d.day.filter(|d| d.len() == 10).unwrap_or_else(clinicflow_store::today);
    ok(cash::day(&a.db, &day).await?)
}

/// Whether cash needs an open drawer.
async fn rule(a: Auth) -> ApiResult<Json<Value>> {
    a.require(Permission::CashViewAll)?;
    ok(json!({"needs_drawer": cash::needs_drawer(&a.db).await?}))
}

#[derive(Deserialize)]
struct Rule {
    needs_drawer: bool,
}

async fn set_rule(a: Auth, Json(r): Json<Rule>) -> ApiResult<Json<Value>> {
    if !a.user.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can change this"));
    }
    let mut tx = a.db.begin().await?;
    cash::set_needs_drawer(&mut tx, r.needs_drawer).await?;
    tx.commit().await?;
    ok(json!({"needs_drawer": r.needs_drawer}))
}

async fn one(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::CashViewAll)?;
    ok(cash::get(&a.db, &id).await?)
}
