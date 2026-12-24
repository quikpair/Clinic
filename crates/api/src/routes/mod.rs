mod abdm;
pub(crate) mod admin;
mod billing;
pub(crate) mod bills;
pub(crate) mod bookings;
pub(crate) mod cash;
mod clinic;
pub(crate) mod clinical;
mod doctors;
mod download;
mod fhir;
mod imports;
pub(crate) mod lab;
pub(crate) mod messages;
pub(crate) mod patients;
mod pay_online;
pub(crate) mod payouts;
mod pharmacy;
pub mod platform;
mod portal;
pub(crate) mod purchasing;
pub(crate) mod queue;
pub(crate) mod radiology;
mod reports;
mod setup;
pub(crate) mod stock;
mod sync;
pub(crate) mod transfers;
mod whatsapp;

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::repo::auth;
use serde::Deserialize;
use serde_json::{Value, json};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

#[derive(serde::Deserialize)]
pub(crate) struct Since {
    since: Option<i64>,
}

/// What changed after `since`: answered at once, or when the next change comes, or empty after 25 seconds. Only the
/// names of tables, so any signed-in person may ask.
pub(crate) async fn changes(db: &clinicflow_store::Db, q: &Since) -> Json<Value> {
    let (now, tables) = db.live().changed(q.since, std::time::Duration::from_secs(25)).await;
    Json(json!({"now": now, "tables": tables}))
}

async fn live(a: Auth, axum::extract::Query(q): axum::extract::Query<Since>) -> Json<Value> {
    changes(&a.db, &q).await
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})) }))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .route("/live", get(live))
        .merge(clinic::routes())
        .merge(billing::routes())
        .merge(pharmacy::routes())
        .merge(whatsapp::routes())
        .merge(platform::routes())
        .merge(setup::routes())
        .merge(sync::routes())
        .merge(admin::routes())
        .merge(patients::routes())
        .merge(doctors::routes())
        .merge(bookings::routes())
        .merge(queue::routes())
        .merge(clinical::routes())
        .merge(lab::routes())
        .merge(radiology::routes())
        .merge(stock::routes())
        .merge(purchasing::routes())
        .merge(transfers::routes())
        .merge(messages::routes())
        .merge(portal::routes())
        .merge(reports::routes())
        .merge(imports::routes())
        .merge(fhir::routes())
        .merge(abdm::routes())
        .merge(bills::routes())
        .merge(cash::routes())
        .merge(payouts::routes())
        .merge(pay_online::routes());

    let mut app = Router::new().nest("/api", api).merge(whatsapp::webhook_routes()).merge(pay_online::webhook_routes()).merge(download::routes());
    if let Some(dir) = &state.ui_dir {
        // The web app (PWA); unknown paths get index.html so client-side routes work on reload.
        app = app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html"))));
    }
    // The desktop and mobile apps call the API from their own origin.
    app.layer(CorsLayer::permissive()).with_state(state)
}

#[derive(Deserialize)]
struct Login {
    /// The clinic's account name (tenant slug).
    clinic: String,
    email: String,
    password: String,
    device_id: Option<String>,
}

async fn login(State(s): State<AppState>, Json(b): Json<Login>) -> ApiResult<Json<Value>> {
    let wrong = || ApiError::invalid("Wrong clinic, email or password");
    let tenant = s.tenants.by_slug(b.clinic.trim().to_lowercase().as_str()).await.map_err(|_| wrong())?;
    crate::auth::open_for_staff(&tenant)?;
    let db = s.tenants.db(&tenant).await?;
    let device = b.device_id.unwrap_or_else(|| "web".into());
    let (token, user) = auth::login(&db, &b.email, &b.password, &device).await.map_err(|_| wrong())?;
    Ok(Json(json!({
        "token": format!("{}.{}", tenant.slug, token),
        "user": user,
        "clinic": {"slug": tenant.slug, "name": tenant.name, "modules": tenant.modules.split(',').map(str::trim).collect::<Vec<_>>()},
    })))
}

async fn logout(a: Auth) -> ApiResult<Json<Value>> {
    auth::logout(&a.db, &a.token).await?;
    Ok(Json(json!({"ok": true})))
}

async fn me(a: Auth) -> Json<Value> {
    Json(json!({
        "user": a.user,
        "clinic": {"slug": a.tenant.slug, "name": a.tenant.name, "modules": a.tenant.modules.split(',').map(str::trim).collect::<Vec<_>>()},
    }))
}
