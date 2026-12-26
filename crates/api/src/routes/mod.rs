mod abdm;
pub(crate) mod account;
pub(crate) mod accounts;
pub(crate) mod admin;
mod ai;
pub(crate) mod attendance;
mod billing;
mod bills;
mod booking_steps;
pub(crate) mod bookings;
mod cash;
mod clinic;
pub(crate) mod clinical;
mod deploy;
mod doctor_tools;
mod doctors;
mod download;
mod export;
mod fhir;
mod fhir_export;
mod imports;
pub(crate) mod lab;
mod legal;
pub(crate) mod messages;
mod operations;
pub(crate) mod patients;
mod pay_first;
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
mod tasks;
pub(crate) mod transfers;
mod whatsapp;

use crate::{AppState, Auth};
use axum::routing::get;
use axum::{Json, Router};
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

/// Everything under `/api`.
pub(crate) fn api() -> Router<AppState> {
    Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})) }))
        .route("/live", get(live))
        .merge(account::routes())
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
        .merge(fhir_export::routes())
        .merge(abdm::routes())
        .merge(bills::routes())
        .merge(cash::routes())
        .merge(pay_first::routes())
        .merge(accounts::routes())
        .merge(payouts::routes())
        .merge(pay_online::routes())
        .merge(export::routes())
        .merge(doctor_tools::routes())
        .merge(booking_steps::routes())
        .merge(ai::routes())
        .merge(tasks::routes())
        .merge(attendance::routes())
        .merge(operations::routes())
        .merge(deploy::routes())
}

pub fn router(state: AppState) -> Router {
    let mut app = Router::new()
        .nest("/api", api())
        .merge(ai::public_routes())
        .merge(whatsapp::webhook_routes())
        .merge(pay_online::webhook_routes())
        .merge(download::routes())
        .merge(legal::routes());
    if let Some(dir) = &state.ui_dir {
        // The web app (PWA); unknown paths get index.html so client-side routes work on reload.
        app = app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html"))));
    }
    operations::started();
    // The desktop and mobile apps call the API from their own origin.
    app.layer(axum::middleware::from_fn(crate::logs::number)).layer(CorsLayer::permissive()).with_state(state)
}
