//! Pharmacy sale returns, purchase orders and reorder suggestions (mock-up pharmacy-returns-orders.html, port step 7e).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{encounters, purchasing, sale_returns};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/pharmacy/sales", get(sales))
        .route("/pharmacy/sales/{id}", get(sale))
        .route("/pharmacy/sales/{id}/return", post(return_sale))
        .route("/pharmacy/orders", get(orders).post(new_order))
        .route("/pharmacy/orders/limit", get(limit).post(set_limit))
        .route("/pharmacy/orders/suggestions", get(suggestions))
        .route("/pharmacy/orders/{id}", get(order).post(save_order))
        .route("/pharmacy/orders/{id}/submit", post(submit))
        .route("/pharmacy/orders/{id}/approve", post(approve))
        .route("/pharmacy/orders/{id}/cancel", post(cancel))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn need(a: &Auth, p: Permission) -> Result<(), ApiError> {
    a.module("pharmacy")?;
    a.require(p)
}

async fn clinic(a: &Auth) -> Result<String, ApiError> {
    match a.user.clinic_id.clone() {
        Some(c) => Ok(c),
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first")),
    }
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    q: String,
}

async fn sales(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacySell)?;
    ok(sale_returns::sales(&a.db, &q.q).await?)
}

async fn sale(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacySell)?;
    ok(sale_returns::sale(&a.db, &id).await?)
}

async fn return_sale(a: Auth, Path(id): Path<String>, Json(b): Json<sale_returns::ReturnIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacySell)?;
    let mut tx = a.db.begin().await?;
    let r = sale_returns::return_sale(&mut tx, &id, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(r)
}

async fn orders(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(purchasing::orders(&a.db).await?)
}

async fn order(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(purchasing::order(&a.db, &id).await?)
}

async fn new_order(a: Auth, Json(b): Json<purchasing::OrderIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let c = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    let id = purchasing::save(&mut tx, None, &c, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn save_order(a: Auth, Path(id): Path<String>, Json(b): Json<purchasing::OrderIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let c = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    purchasing::save(&mut tx, Some(&id), &c, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn submit(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    let status = purchasing::submit(&mut tx, &id, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"status": status}))
}

async fn approve(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyApproveOrders)?;
    let mut tx = a.db.begin().await?;
    purchasing::approve(&mut tx, &id, &a.user.id, a.user.is_admin()).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Why {
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(b): Json<Why>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    purchasing::cancel(&mut tx, &id, &b.reason).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn suggestions(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(purchasing::suggestions(&a.db).await?)
}

async fn limit(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(json!({"above": purchasing::limit(&a.db).await?}))
}

#[derive(Deserialize)]
struct Limit {
    above: i64,
}

async fn set_limit(a: Auth, Json(b): Json<Limit>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    if !a.user.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can change this"));
    }
    let mut tx = a.db.begin().await?;
    purchasing::set_limit(&mut tx, b.above).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}
