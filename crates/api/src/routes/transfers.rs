//! Stock moved between the company's clinics (mock-up stock-transfers.html, port step 7f).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::{Permission, Role};
use clinicflow_store::repo::central;
use clinicflow_store::repo::transfers::{self, Who};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/pharmacy/transfers", get(list).post(create))
        .route("/pharmacy/transfers/medicines", get(find))
        .route("/pharmacy/central", get(central_store))
        .route("/pharmacy/central/choose", post(choose))
        .route("/pharmacy/central/supply", post(supply))
        .route("/pharmacy/central/order", post(order))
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

/// Administrators of the whole company, not of one clinic.
fn can_choose(a: &Auth) -> bool {
    a.user.role_list().contains(&Role::CompanyAdmin)
}

/// As [`who`]; a company administrator works for every clinic here, whichever is their own.
fn central_who(a: &Auth) -> Result<Who<'_>, ApiError> {
    let w = who(a)?;
    Ok(if can_choose(a) { Who { clinic: None, ..w } } else { w })
}

async fn central_store(a: Auth) -> ApiResult<Json<Value>> {
    let mut v = json!(central::overview(&a.db, central_who(&a)?).await?);
    v["can_choose"] = json!(can_choose(&a));
    ok(v)
}

#[derive(Deserialize)]
struct Choose {
    #[serde(default)]
    clinic: Option<String>,
}

async fn choose(a: Auth, Json(b): Json<Choose>) -> ApiResult<Json<Value>> {
    a.module("pharmacy")?;
    if !can_choose(&a) {
        return Err(ApiError::forbidden("Only a company administrator can choose the central store"));
    }
    let mut tx = a.db.begin().await?;
    central::choose(&mut tx, b.clinic.as_deref().filter(|c| !c.is_empty())).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Lines<T> {
    lines: Vec<T>,
}

async fn supply(a: Auth, Json(b): Json<Lines<central::Give>>) -> ApiResult<Json<Value>> {
    let w = central_who(&a)?;
    let mut tx = a.db.begin().await?;
    let made = central::supply(&mut tx, &b.lines, w).await?;
    tx.commit().await?;
    ok(json!({"made": made.len()}))
}

async fn order(a: Auth, Json(b): Json<Lines<central::BuyLine>>) -> ApiResult<Json<Value>> {
    let w = central_who(&a)?;
    let mut tx = a.db.begin().await?;
    let made = central::order(&mut tx, &b.lines, w).await?;
    tx.commit().await?;
    ok(json!({"made": made.len()}))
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
