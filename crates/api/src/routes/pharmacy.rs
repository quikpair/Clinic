//! Pharmacy counter.

use crate::error::ApiResult;
use crate::{AppState, Auth};
use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::pharmacy;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new().route("/pharmacy/prescriptions", get(waiting)).route("/pharmacy/medicines", get(medicines)).route("/pharmacy/sales", post(sell))
}

async fn waiting(a: Auth) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    Ok(Json(json!({"data": pharmacy::waiting(&a.db).await?})))
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    q: String,
}

async fn medicines(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    Ok(Json(json!({"data": pharmacy::search(&a.db, &q.q, 30).await?})))
}

async fn sell(State(s): State<AppState>, a: Auth, Json(sale): Json<pharmacy::Sale>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    let mut tx = a.db.begin().await?;
    let out = pharmacy::sell(&mut tx, &sale, &a.user.id, a.user.role().can(Permission::BillsDiscountAny), s.max_discount_pct).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": out})))
}
