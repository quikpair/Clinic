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
mod expenses;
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
mod staff;
pub(crate) mod stock;
mod sync;
mod tasks;
pub mod this_pc;
pub(crate) mod transfers;
mod whatsapp;

use crate::{AppState, Auth};
use axum::extract::Request;
use axum::http::HeaderValue;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, VARY};
use axum::middleware::Next;
use axum::response::Response;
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
        .merge(this_pc::routes())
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
        .merge(expenses::routes())
        .merge(export::routes())
        .merge(doctor_tools::routes())
        .merge(booking_steps::routes())
        .merge(ai::routes())
        .merge(tasks::routes())
        .merge(attendance::routes())
        .merge(staff::routes())
        .merge(operations::routes())
        .merge(deploy::routes())
}

/// The app's code has a new file name in every version, so browsers may keep it. All else is asked for again, so that a
/// new version shows at once.
async fn keep_app_files(r: Request, next: Next) -> Response {
    let versioned = r.uri().path().starts_with("/clinicflow-clinic-ui-");
    let mut r = next.run(r).await;
    // An old name gets index.html, which must not be kept under it.
    let page = r.headers().get(CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
    let keep = versioned && r.status().is_success() && !page;
    let value = if keep { "public, max-age=31536000, immutable" } else { "no-cache" };
    r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(value));
    // The same address has a compressed and a plain copy.
    r.headers_mut().append(VARY, HeaderValue::from_static("accept-encoding"));
    r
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
        // The .br and .gz copies are made when a release is installed (deploy/install.sh).
        let files = ServeDir::new(dir).precompressed_br().precompressed_gzip().fallback(ServeFile::new(dir.join("index.html")));
        app = app.fallback_service(Router::new().fallback_service(files).layer(axum::middleware::from_fn(keep_app_files)));
    }
    operations::started();
    // The desktop and mobile apps call the API from their own origin.
    app.layer(axum::middleware::from_fn(crate::logs::number)).layer(CorsLayer::permissive()).with_state(state)
}
