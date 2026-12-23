//! Doctors' revenue share and payouts (mock-up docs/mockups/cash-and-payouts.html, port step 7c).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::payouts;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/payouts", get(list).post(pay))
        .route("/payouts/due", get(due))
        .route("/payouts/statement", get(statement))
        .route("/payouts/rules", get(rules).post(add_rule))
        .route("/payouts/rules/{id}/end", post(end_rule))
        .route("/payouts/{id}", get(one))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn need(a: &Auth) -> Result<(), ApiError> {
    a.module("billing")?;
    a.require(Permission::BillingPayouts)
}

#[derive(Deserialize)]
struct Upto {
    #[serde(default)]
    upto: Option<String>,
    #[serde(default)]
    practitioner_id: String,
}

fn upto(u: Option<String>) -> String {
    u.filter(|d| d.len() == 10).unwrap_or_else(clinicflow_store::today)
}

async fn due(a: Auth, Query(q): Query<Upto>) -> ApiResult<Json<Value>> {
    need(&a)?;
    ok(payouts::due(&a.db, &upto(q.upto)).await?)
}

async fn statement(a: Auth, Query(q): Query<Upto>) -> ApiResult<Json<Value>> {
    need(&a)?;
    ok(payouts::statement(&a.db, &q.practitioner_id, &upto(q.upto)).await?)
}

async fn pay(a: Auth, Json(b): Json<payouts::PayIn>) -> ApiResult<Json<Value>> {
    need(&a)?;
    let clinic = super::cash::clinic_of(&a).await?;
    let mut tx = a.db.begin().await?;
    let p = payouts::pay(&mut tx, &clinic, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(p)
}

async fn list(a: Auth) -> ApiResult<Json<Value>> {
    need(&a)?;
    ok(payouts::payouts(&a.db).await?)
}

async fn one(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a)?;
    ok(payouts::payout(&a.db, &id).await?)
}

async fn rules(a: Auth) -> ApiResult<Json<Value>> {
    need(&a)?;
    ok(payouts::rules(&a.db).await?)
}

async fn add_rule(a: Auth, Json(b): Json<payouts::RuleIn>) -> ApiResult<Json<Value>> {
    need(&a)?;
    let mut tx = a.db.begin().await?;
    let id = payouts::add_rule(&mut tx, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn end_rule(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a)?;
    let mut tx = a.db.begin().await?;
    payouts::end_rule(&mut tx, &id).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}
