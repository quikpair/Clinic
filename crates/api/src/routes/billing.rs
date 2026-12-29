//! Reception billing counter.

use crate::error::ApiResult;
use crate::{AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::billing;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/billing/ready", get(ready))
        .route("/billing/services", get(services))
        .route("/billing/ready/{invoice}/put-aside", post(put_aside))
        .route("/billing/accounts", get(accounts).post(add_account))
        .route("/billing/accounts/all", get(all_accounts))
        .route("/billing/accounts/{id}/details", get(account_details).post(save_account))
        .route("/billing/invoices", post(create))
        .route("/billing/today", get(today))
}

async fn ready(a: Auth) -> ApiResult<Json<Value>> {
    a.module("billing")?;
    a.require(Permission::InvoicesCreate)?;
    Ok(Json(json!({"data": billing::ready_to_bill(&a.db, a.user.clinic_id.as_deref()).await?})))
}

async fn services(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": billing::services(&a.db, a.user.clinic_id.as_deref()).await?})))
}

#[derive(Deserialize)]
struct Why {
    reason: String,
}

async fn put_aside(a: Auth, Path(id): Path<String>, Json(b): Json<Why>) -> ApiResult<Json<Value>> {
    a.module("billing")?;
    a.require(Permission::InvoicesCreate)?;
    let mut tx = a.db.begin().await?;
    billing::put_aside(&mut tx, &id, &b.reason).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": true})))
}

/// Insurance and company accounts are kept by whoever settles them.
fn keeps_accounts(a: &Auth) -> ApiResult<()> {
    a.module("billing")?;
    Ok(a.require(Permission::CashViewAll)?)
}

async fn all_accounts(a: Auth) -> ApiResult<Json<Value>> {
    keeps_accounts(&a)?;
    Ok(Json(json!({"data": billing::credit_accounts(&a.db, true).await?})))
}

async fn account_details(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    keeps_accounts(&a)?;
    Ok(Json(json!({"data": billing::account_details(&a.db, &id).await?})))
}

async fn write_account(a: Auth, id: Option<&str>, b: billing::AccountInput) -> ApiResult<Json<Value>> {
    keeps_accounts(&a)?;
    let mut tx = a.db.begin().await?;
    let id = billing::save_account(&mut tx, id, &b).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": {"id": id}})))
}

async fn add_account(a: Auth, Json(b): Json<billing::AccountInput>) -> ApiResult<Json<Value>> {
    write_account(a, None, b).await
}

async fn save_account(a: Auth, Path(id): Path<String>, Json(b): Json<billing::AccountInput>) -> ApiResult<Json<Value>> {
    write_account(a, Some(&id), b).await
}

async fn accounts(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": billing::credit_accounts(&a.db, false).await?})))
}

async fn create(State(s): State<AppState>, a: Auth, Json(b): Json<billing::CounterBill>) -> ApiResult<Json<Value>> {
    a.module("billing")?;
    a.require(Permission::InvoicesCreate)?;
    if b.payment.is_some() {
        a.require(Permission::PaymentsCollect)?;
    }
    let mut tx = a.db.begin().await?;
    let out = billing::counter_bill(&mut tx, &b, &a.user.id, a.user.clinic_id.as_deref(), a.can(Permission::InvoicesDiscountAny), s.max_discount_pct).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": out})))
}

#[derive(Deserialize)]
struct Src {
    #[serde(alias = "source")]
    source_module: Option<String>,
}

async fn today(a: Auth, Query(q): Query<Src>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": billing::billed_today(&a.db, q.source_module.as_deref().unwrap_or("reception")).await?})))
}
