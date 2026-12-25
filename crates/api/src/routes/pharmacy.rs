//! Pharmacy counter.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{encounters, pharmacy, reservations};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/pharmacy/prescriptions", get(waiting))
        .route("/pharmacy/orders/{id}/keep", post(keep))
        .route("/pharmacy/orders/{id}/put-back", post(put_back))
        .route("/pharmacy/medicines", get(medicines))
        .route("/pharmacy/sales", post(sell))
}

/// The user's clinic, or the first one for someone who works for all of them.
async fn clinic(a: &Auth) -> Result<String, ApiError> {
    match a.user.clinic_id.clone() {
        Some(c) => Ok(c),
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first")),
    }
}

async fn waiting(a: Auth) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    Ok(Json(json!({"data": pharmacy::waiting(&a.db, &clinic(&a).await?).await?})))
}

/// Keep a prescription's medicines aside for two hours.
async fn keep(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    let clinic = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    let units = reservations::reserve(&mut tx, &clinic, &id, &a.user.id).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": {"units": units}})))
}

async fn put_back(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    let clinic = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    reservations::release(&mut tx, &clinic, &id, &a.user.id).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": {"ok": true}})))
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    q: String,
}

async fn medicines(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    Ok(Json(json!({"data": pharmacy::search(&a.db, &clinic(&a).await?, &q.q, 30).await?})))
}

async fn sell(State(s): State<AppState>, a: Auth, Json(sale): Json<pharmacy::Sale>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    let clinic = clinic(&a).await?;
    let mut tx = a.db.begin().await?;
    let out = pharmacy::sell(&mut tx, &sale, &a.user.id, &clinic, a.can(Permission::InvoicesDiscountAny), s.max_discount_pct).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": out})))
}
