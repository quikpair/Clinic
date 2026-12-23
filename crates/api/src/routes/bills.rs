//! Billing back office (mock-up docs/mockups/billing-desk.html, port step 7b): bills, void, refund, who owes what,
//! an account paying its bills, and one day's collections.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{billing, bills, encounters};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/billing/bills", get(list))
        .route("/billing/bills/{id}", get(bill))
        .route("/billing/bills/{id}/void", post(void))
        .route("/billing/bills/{id}/refund", post(refund))
        .route("/billing/outstanding", get(outstanding))
        .route("/billing/accounts/{id}", get(account))
        .route("/billing/accounts/{id}/settle", post(settle))
        .route("/billing/collections", get(collections))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn need(a: &Auth, p: Permission) -> Result<(), ApiError> {
    a.module("billing")?;
    a.require(p)
}

async fn list(a: Auth, Query(q): Query<bills::BillsQ>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::list(&a.db, &q).await?)
}

async fn bill(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::bill(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn void(a: Auth, Path(id): Path<String>, Json(b): Json<Reason>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let mut tx = a.db.begin().await?;
    bills::void(&mut tx, &id, &b.reason).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn refund(a: Auth, Path(id): Path<String>, Json(b): Json<bills::RefundIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let mut tx = a.db.begin().await?;
    let r = bills::refund(&mut tx, &id, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(r)
}

#[derive(Deserialize)]
struct Kind {
    #[serde(default)]
    kind: String,
}

async fn outstanding(a: Auth, Query(k): Query<Kind>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::outstanding(&a.db, &k.kind).await?)
}

async fn account(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::account(&a.db, &id).await?)
}

async fn settle(a: Auth, Path(id): Path<String>, Json(p): Json<billing::PaymentIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingCredit)?;
    let clinic = match a.user.clinic_id.clone() {
        Some(c) => c,
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first"))?,
    };
    let mut tx = a.db.begin().await?;
    let receipt_no = bills::settle(&mut tx, &id, &clinic, &p, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"receipt_no": receipt_no}))
}

#[derive(Deserialize)]
struct Day {
    #[serde(default)]
    day: Option<String>,
}

async fn collections(a: Auth, Query(d): Query<Day>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    let day = d.day.filter(|d| !d.is_empty()).unwrap_or_else(clinicflow_store::today);
    ok(bills::collections(&a.db, &day).await?)
}
