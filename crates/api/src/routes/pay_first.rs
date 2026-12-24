//! Pay first (mock-up docs/mockups/pay-first.html, port step 14b).

use super::admin::Admin;
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::Query;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::pay_first::STAGES;
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{booking_steps, pay_first};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn routes() -> Router<AppState> {
    Router::new().route("/admin/pay-first", get(rules).post(set_rules)).route("/pay-first/allow", post(allow))
}

#[derive(Deserialize)]
struct For {
    #[serde(default)]
    clinic_id: String,
}

fn may(ad: &Admin, clinic_id: &str) -> Result<(), ApiError> {
    ad.a.module("billing")?;
    if ad.scope.all || (!clinic_id.is_empty() && ad.scope.clinics.iter().any(|c| c == clinic_id)) {
        Ok(())
    } else {
        Err(ApiError::forbidden("You can change this for your own clinics only"))
    }
}

async fn rules(ad: Admin, Query(q): Query<For>) -> ApiResult<Json<Value>> {
    ad.a.module("billing")?;
    let clinics: Vec<Value> = booking_steps::clinics(&ad.a.db).await?.into_iter().map(|c| json!({"id": c.id, "name": c.name})).collect();
    let mut tx = ad.a.db.begin().await?;
    let rules = pay_first::rules(&mut tx, &q.clinic_id).await?;
    let stages: Vec<Value> = STAGES.iter().map(|(k, l)| json!({"key": k, "label": l})).collect();
    Ok(Json(json!({"data": {"rules": rules, "stages": stages, "clinics": clinics, "can_change": may(&ad, &q.clinic_id).is_ok()}})))
}

async fn set_rules(ad: Admin, Query(q): Query<For>, Json(b): Json<BTreeMap<String, String>>) -> ApiResult<Json<Value>> {
    may(&ad, &q.clinic_id)?;
    let mut tx = ad.a.db.begin().await?;
    pay_first::set_rules(&mut tx, &q.clinic_id, &b).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": true})))
}

#[derive(Deserialize)]
struct Allow {
    stage: String,
    id: String,
    reason: String,
}

async fn allow(a: Auth, Json(b): Json<Allow>) -> ApiResult<Json<Value>> {
    a.require(Permission::PaymentsGoAhead)?;
    let mut tx = a.db.begin().await?;
    pay_first::allow(&mut tx, &b.stage, &b.id, &b.reason, &a.user.id).await?;
    tx.commit().await?;
    Ok(Json(json!({"data": true})))
}
