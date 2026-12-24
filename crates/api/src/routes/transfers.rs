//! Stock moved between the company's clinics (mock-up stock-transfers.html, port step 7f).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::transfers::{self, Who};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/pharmacy/transfers", get(list).post(create))
        .route("/pharmacy/transfers/medicines", get(find))
        .route("/pharmacy/transfers/{id}", get(detail))
        .route("/pharmacy/transfers/{id}/approve", post(approve))
        .route("/pharmacy/transfers/{id}/send", post(send))
        .route("/pharmacy/transfers/{id}/receive", post(receive))
        .route("/pharmacy/transfers/{id}/cancel", post(cancel))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// Everyone who keeps stock; approving is checked by the store with `approver`.
fn who(a: &Auth) -> Result<Who<'_>, ApiError> {
    a.module("pharmacy")?;
    a.require(Permission::PharmacyStock)?;
    Ok(Who { user_id: &a.user.id, clinic: a.user.clinic_id.as_deref(), approver: a.can(Permission::PharmacyApproveTransfers) })
}

async fn list(a: Auth) -> ApiResult<Json<Value>> {
    ok(transfers::list(&a.db, who(&a)?).await?)
}

async fn detail(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    ok(transfers::detail(&a.db, &id, who(&a)?).await?)
}

#[derive(Deserialize)]
struct Find {
    from: String,
    to: String,
    #[serde(default)]
    q: String,
}

async fn find(a: Auth, Query(f): Query<Find>) -> ApiResult<Json<Value>> {
    who(&a)?;
    ok(transfers::find(&a.db, &f.from, &f.to, &f.q).await?)
}

async fn create(a: Auth, Json(b): Json<transfers::TransferIn>) -> ApiResult<Json<Value>> {
    let w = who(&a)?;
    let mut tx = a.db.begin().await?;
    let id = transfers::create(&mut tx, &b, w).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn approve(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let w = who(&a)?;
    a.require(Permission::PharmacyApproveTransfers)?;
    let mut tx = a.db.begin().await?;
    transfers::approve(&mut tx, &id, w).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Sending {
    #[serde(default)]
    sending: BTreeMap<String, i64>,
}

async fn send(a: Auth, Path(id): Path<String>, Json(b): Json<Sending>) -> ApiResult<Json<Value>> {
    let w = who(&a)?;
    let mut tx = a.db.begin().await?;
    transfers::send(&mut tx, &id, &b.sending, w).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn receive(a: Auth, Path(id): Path<String>, Json(b): Json<transfers::Receive>) -> ApiResult<Json<Value>> {
    let w = who(&a)?;
    let mut tx = a.db.begin().await?;
    transfers::receive(&mut tx, &id, &b, w).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Why {
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(b): Json<Why>) -> ApiResult<Json<Value>> {
    let w = who(&a)?;
    let mut tx = a.db.begin().await?;
    transfers::cancel(&mut tx, &id, &b.reason, w).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}
