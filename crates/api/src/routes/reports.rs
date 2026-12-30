//! Reports (port step 9a): `/reports/summary` and `/reports/tables/{kind}` for a period of up to a year.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use clinicflow_domain::report::{REPORTS, Report};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::reports::{self, Period};
use clinicflow_store::repo::{attendance, report_email};
use clinicflow_store::{StoreError, now_ms};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/reports/clinics", get(clinics))
        .route("/reports/summary", get(summary))
        .route("/reports/tables/{kind}", get(table))
        .route("/reports/email", get(email).post(set_email))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

#[derive(Deserialize)]
struct Q {
    from: String,
    to: String,
    clinic: Option<String>,
}

async fn period(a: &Auth, q: &Q) -> Result<Period, ApiError> {
    Ok(Period::new(&q.from, &q.to, q.clinic.as_deref(), &reports::clinics_of(&a.db, &a.user.id).await?)?)
}

fn may(a: &Auth, kind: &str) -> Result<(), ApiError> {
    let r = Report::find(kind).ok_or(StoreError::NotFound)?;
    if !r.in_plan(|m| a.tenant.has_module(m)) {
        a.module(r.modules[0])?;
    }
    if r.allowed(|p| a.can(p)) { Ok(()) } else { Err(ApiError::forbidden("You do not have access to this")) }
}

/// When the signed-in person gets the summary by email.
async fn email(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    a.require(Permission::ReportsView)?;
    let on = report_email::of(&a.db, &a.user.id).await?;
    let times: Vec<Value> = report_email::TIMES.iter().map(|t| json!({"key": t.0, "label": t.1, "on": on.iter().any(|o| o == t.0)})).collect();
    ok(json!({"to": a.user.email, "ready": s.whatsapp.reach().1, "times": times}))
}

#[derive(Deserialize)]
struct Email {
    on: Vec<String>,
}

async fn set_email(a: Auth, Json(b): Json<Email>) -> ApiResult<Json<Value>> {
    a.require(Permission::ReportsView)?;
    let mut tx = a.db.begin().await?;
    report_email::set(&mut tx, &a.user.id, &b.on).await?;
    tx.commit().await?;
    ok(true)
}

async fn clinics(a: Auth) -> ApiResult<Json<Value>> {
    if !REPORTS.iter().any(|r| may(&a, r.key).is_ok()) {
        return Err(ApiError::forbidden("You do not have access to this"));
    }
    ok(reports::clinics(&a.db, &reports::clinics_of(&a.db, &a.user.id).await?).await?)
}

async fn summary(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    may(&a, "summary")?;
    ok(reports::summary(&a.db, &period(&a, &q).await?).await?)
}

async fn table(a: Auth, Path(kind): Path<String>, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    may(&a, &kind)?;
    if kind == "attendance" {
        // Who sees whose days is attendance's own rule, not the clinics of the person's roles.
        let scope = attendance::scope(&a.db, &a.user.id).await?;
        return ok(attendance::report(&a.db, &scope, &q.from, &q.to, q.clinic.as_deref(), now_ms()).await?);
    }
    ok(reports::table(&a.db, &kind, &period(&a, &q).await?).await?)
}
