//! Bank and cash accounts (mock-up docs/mockups/accounts.html, port step 14a). Whoever sees all drawers sees the
//! accounts and moves money between them; an administrator adds accounts and says where payments go.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::accounts::{self, AccountIn, MoveIn};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts", get(list).post(save))
        .route("/accounts/ways", post(ways))
        .route("/accounts/moves", post(move_money))
        .route("/accounts/moves/{id}/cancel", post(cancel))
        .route("/accounts/{id}/statement", get(statement))
}

fn need(a: &Auth) -> Result<(), ApiError> {
    a.module("billing")?;
    a.require(Permission::CashViewAll)
}

fn admin(a: &Auth) -> Result<(), ApiError> {
    need(a)?;
    if a.user.is_admin() { Ok(()) } else { Err(ApiError::forbidden("Only an administrator can change accounts")) }
}

async fn list(a: Auth) -> ApiResult<Json<Value>> {
    need(&a)?;
    Ok(Json(json!({"data": accounts::balances(&a.db).await?})))
}

async fn save(a: Auth, Json(b): Json<AccountIn>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    let mut tx = a.db.begin().await?;
    let id = accounts::save(&mut tx, &b).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": {"id": id}})))
}

async fn ways(a: Auth, Json(b): Json<BTreeMap<String, String>>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    let mut tx = a.db.begin().await?;
    accounts::set_ways(&mut tx, &b).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": true})))
}

async fn move_money(a: Auth, Json(b): Json<MoveIn>) -> ApiResult<Json<Value>> {
    need(&a)?;
    let mut tx = a.db.begin().await?;
    let id = accounts::move_money(&mut tx, &b, &a.user.id).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": {"id": id}})))
}

async fn cancel(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a)?;
    let mut tx = a.db.begin().await?;
    accounts::cancel_move(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": true})))
}

#[derive(Deserialize)]
struct Days {
    from: String,
    to: String,
}

async fn statement(a: Auth, Path(id): Path<String>, Query(q): Query<Days>) -> ApiResult<Json<Value>> {
    need(&a)?;
    Ok(Json(json!({"data": accounts::statement(&a.db, &id, &q.from, &q.to).await?})))
}
