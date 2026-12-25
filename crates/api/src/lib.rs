//! ClinicFlow HTTP API. The same router runs in the cloud (Postgres) and inside the clinic hub (SQLite).

mod assistant;
mod auth;
mod error;
mod excel;
pub mod logs;
pub mod routes;
pub mod storage;
pub mod sync;

pub use auth::Auth;
pub use error::ApiError;

use clinicflow_abdm::Abdm;
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_store::Tenants;

#[derive(Clone)]
pub struct AppState {
    pub tenants: Tenants,
    pub whatsapp: WhatsApp,
    /// Port step 9h.
    pub payments: clinicflow_notify::pay::Payments,
    /// Port step 9f.
    pub abdm: Abdm,
    /// Non-administrators may give up to this discount (organisation setting; default 20 %).
    pub max_discount_pct: i64,
    /// Where the built web UI lives (served at `/`), if any.
    pub ui_dir: Option<std::path::PathBuf>,
    /// Desktop app: offer "Set up this clinic" (`/api/setup`) while no company exists yet.
    pub first_run_setup: bool,
    /// Uploaded files (patient documents) on this server: `<files_dir>/<company>/<id>`.
    pub files_dir: std::path::PathBuf,
    /// Short-lived private links to open a file (token → what it opens). Kept in memory: a restart ends them.
    pub links: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, routes::patients::FileLink>>>,
    /// Online booking: phones that passed their code (ticket → phone). In memory, like `links`.
    pub tickets: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, routes::bookings::Ticket>>>,
}

pub fn router(state: AppState) -> axum::Router {
    routes::router(state)
}
