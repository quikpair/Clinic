//! Reception billing counter.

use crate::error::ApiResult;
use crate::{AppState, Auth};
use axum::extract::{Query, State};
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
        .route("/billing/accounts", get(accounts))
        .route("/billing/invoices", post(create))
        .route("/billing/today", get(today))
}

async fn ready(a: Auth) -> ApiResult<Json<Value>> {
    a.module("billing")?;
    a.require(Permission::InvoicesCreate)?;
    Ok(Json(json!({"data": billing::ready_to_bill(&a.db).await?})))
}

async fn services(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": billing::services(&a.db, a.user.clinic_id.as_deref()).await?})))
}

async fn accounts(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": billing::credit_accounts(&a.db).await?})))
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
