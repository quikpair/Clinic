//! First run of the desktop app (D-10): with no company yet, the screens offer "Set up this clinic". The company,
//! its first clinic and the owner login are created in this computer's own PostgreSQL, the same way super admin
//! creates a company with its own database. Only when the server was started for it (`first_run_setup`).

use crate::error::ApiResult;
use crate::routes::platform::MODULES;
use crate::{ApiError, AppState};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use clinicflow_store::platform::Place;
use clinicflow_store::repo::setup::Company;
use serde::Deserialize;
use serde_json::{Value, json};

/// One setup at a time, so two clicks never make two companies.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn routes() -> Router<AppState> {
    Router::new().route("/setup", get(status).post(setup))
}

async fn needed(s: &AppState) -> ApiResult<bool> {
    Ok(s.first_run_setup && s.tenants.list().await?.is_empty())
}

async fn status(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"needed": needed(&s).await?})))
}

#[derive(Deserialize)]
struct Setup {
    slug: String,
    company: Company,
}

async fn setup(State(s): State<AppState>, Json(b): Json<Setup>) -> ApiResult<Json<Value>> {
    let _one = ONE_AT_A_TIME.lock().await;
    if !needed(&s).await? {
        return Err(ApiError::new(axum::http::StatusCode::CONFLICT, "conflict", "This computer is already set up. Sign in instead."));
    }
    let modules = MODULES.iter().map(|(k, _)| *k).filter(|k| *k != "whatsapp").collect::<Vec<_>>().join(",");
    let t = s.tenants.create_company(b.slug.trim(), &modules, 1, &Place::OurServer, &b.company, None).await?;
    Ok(Json(json!({"clinic": t.slug})))
}
