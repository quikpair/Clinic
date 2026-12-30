//! Pharmacy stock back office (mock-up docs/mockups/pharmacy-stock.html, port step 7a).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{encounters, stock};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/pharmacy/stock", get(shelf))
        .route("/pharmacy/stock/{medicine_id}", get(medicine))
        .route("/pharmacy/stock/adjust", post(adjust))
        .route("/pharmacy/stock/{medicine_id}/level", post(level))
        .route("/pharmacy/stock/{medicine_id}/barcodes", post(barcodes))
        .route("/pharmacy/catalog", post(add_medicine))
        .route("/pharmacy/catalog/{id}", post(save_medicine))
        .route("/pharmacy/catalog/{id}/stop", post(stop_medicine))
        .route("/pharmacy/receipts", get(receipts).post(receive))
        .route("/pharmacy/suppliers", get(suppliers).post(add_supplier))
        .route("/pharmacy/suppliers/{id}", get(account).post(save_supplier))
        .route("/pharmacy/suppliers/{id}/pay", post(pay))
        .route("/pharmacy/suppliers/{id}/return", post(return_goods))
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
struct ShelfQ {
    #[serde(default)]
    q: String,
    #[serde(default)]
    filter: String,
}

async fn shelf(a: Auth, Query(q): Query<ShelfQ>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(stock::shelf(&a.db, &clinic(&a).await?, &q.q, &q.filter).await?)
}

async fn medicine(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(stock::medicine(&a.db, &clinic(&a).await?, &id).await?)
}

async fn adjust(a: Auth, Json(b): Json<stock::Adjust>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let c = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    stock::adjust(&mut tx, &c, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Level {
    reorder_level: i64,
    #[serde(default)]
    refill_to: Option<i64>,
}

/// This clinic's own reorder level.
async fn level(a: Auth, Path(id): Path<String>, Json(b): Json<Level>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let c = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    clinicflow_store::repo::central::set_level(&mut tx, &c, &id, b.reorder_level, b.refill_to).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Barcodes {
    barcodes: Vec<String>,
}

async fn barcodes(a: Auth, Path(id): Path<String>, Json(b): Json<Barcodes>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    stock::set_barcodes(&mut tx, &id, &b.barcodes).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn add_medicine(a: Auth, Json(b): Json<stock::NewMedicine>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    let id = stock::add_medicine(&mut tx, &b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn save_medicine(a: Auth, Path(id): Path<String>, Json(b): Json<stock::NewMedicine>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    stock::save_medicine(&mut tx, Some(&id), &b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn stop_medicine(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    stock::stop_medicine(&mut tx, &id).await?;
    tx.commit().await?;
    ok(true)
}

async fn save_supplier(a: Auth, Path(id): Path<String>, Json(b): Json<stock::SupplierIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    stock::save_supplier(&mut tx, Some(&id), &b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn receipts(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(stock::receipts(&a.db, 50).await?)
}

async fn receive(a: Auth, Json(b): Json<stock::Receive>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let c = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    let r = stock::receive(&mut tx, &c, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(r)
}

async fn suppliers(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(stock::suppliers(&a.db).await?)
}

async fn add_supplier(a: Auth, Json(b): Json<stock::SupplierIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    let mut tx = a.db.begin().await?;
    let id = stock::add_supplier(&mut tx, &b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn account(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacyStock)?;
    ok(stock::account(&a.db, &id).await?)
}

async fn pay(a: Auth, Path(id): Path<String>, Json(b): Json<stock::PayIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacySuppliers)?;
    let mut tx = a.db.begin().await?;
    stock::pay(&mut tx, &id, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn return_goods(a: Auth, Path(id): Path<String>, Json(b): Json<stock::ReturnIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PharmacySuppliers)?;
    let c = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    let credit = stock::return_goods(&mut tx, &c, &id, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"credit": credit}))
}
