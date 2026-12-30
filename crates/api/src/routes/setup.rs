//! First run of the desktop app (D-10): with no company yet, the screens offer "Set up this clinic". The company,
//! its first clinic and the owner login are created in this computer's own PostgreSQL, the same way super admin
//! creates a company with its own database. Only when the server was started for it (`first_run_setup`).

use crate::error::ApiResult;
use crate::routes::platform::MODULES;
use crate::{ApiError, AppState};
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::platform::Place;
use clinicflow_store::repo::setup::Company;
use serde::Deserialize;
use serde_json::{Value, json};

/// One setup at a time, so two clicks never make two companies.
pub(super) static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn routes() -> Router<AppState> {
    Router::new().route("/setup", get(status).post(setup)).route("/setup/connect", post(connect))
}

pub(super) async fn needed(s: &AppState) -> ApiResult<bool> {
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

#[derive(Deserialize)]
struct ConnectPc {
    /// ClinicFlow online's address, e.g. `https://clinic-dev.quikpair.com`.
    cloud: String,
    clinic: String,
    email: String,
    password: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    name: String,
}

/// The cloud address as typed: `clinic.example.com`, `https://clinic.example.com/`, `…/api` all mean the same.
fn cloud_address(typed: &str) -> Result<String, ApiError> {
    let t = typed.trim().trim_end_matches('/');
    let t = t.strip_suffix("/api").unwrap_or(t);
    let url = if t.starts_with("https://") || t.starts_with("http://") { t.to_owned() } else { format!("https://{t}") };
    let host = url.split("://").nth(1).unwrap_or_default();
    if host.is_empty() || host.contains(' ') || (!host.contains(['.', ':']) && host != "localhost") {
        return Err(ApiError::invalid("Type the ClinicFlow online address, e.g. clinic.example.com"));
    }
    Ok(url)
}

/// First run, the other way: this PC joins a company that already works in ClinicFlow online. A clinic admin signs
/// in; the cloud gives the PC its code (S1…) and token; the company is copied here, then kept in step (doc 03).
async fn connect(State(s): State<AppState>, Json(b): Json<ConnectPc>) -> ApiResult<Json<Value>> {
    let _one = ONE_AT_A_TIME.lock().await;
    if !needed(&s).await? {
        return Err(ApiError::new(axum::http::StatusCode::CONFLICT, "conflict", "This computer is already set up. Sign in instead."));
    }
    let cloud = cloud_address(&b.cloud)?;
    let device = s.tenants.control().device_id().to_owned();
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build().unwrap_or_default();
    let name = if b.name.trim().is_empty() { "Clinic PC".to_owned() } else { b.name.trim().to_owned() };
    let reply: Value = crate::sync::post_json(
        &client,
        &format!("{cloud}/api/sync/connect"),
        None,
        &json!({"clinic": b.clinic.trim(), "email": b.email.trim(), "password": b.password, "code": b.code, "name": name, "device_id": device, "empty": true}),
    )
    .await?;
    let text = |v: &Value| {
        v.as_str().map(String::from).ok_or_else(|| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "cloud", "ClinicFlow online sent an unexpected answer"))
    };
    let (code, token) = (text(&reply["code"])?, text(&reply["token"])?);
    let (slug, company, modules) = (text(&reply["company"]["slug"])?, text(&reply["company"]["name"])?, text(&reply["company"]["modules"])?);
    if reply["schema"].as_i64() != Some(clinicflow_store::sync::schema_version()) {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            "This app and ClinicFlow online are on different versions. Update the app, then connect.",
        ));
    }
    let sealed = s.tenants.sealer().seal(&token)?;
    let t = s
        .tenants
        .create_with(&slug, &company, &modules, 1, &Place::OurServer, |db| async move {
            clinicflow_store::sync::become_node(&db, &cloud, &code, &sealed).await?;
            clinicflow_store::sync::round(&db, &crate::sync::Http::new(&cloud, &token)).await?;
            clinicflow_store::sync::set_state(&db, "last.ok_at", &clinicflow_store::now_ms().to_string()).await
        })
        .await?;
    tracing::info!(company = %t.slug, "this PC is connected to ClinicFlow online");
    Ok(Json(json!({"clinic": t.slug})))
}

#[cfg(test)]
mod tests {
    #[test]
    fn cloud_address_as_typed() {
        for typed in ["clinic.example.com", "https://clinic.example.com/", "https://clinic.example.com/api", " clinic.example.com/api/ "] {
            assert_eq!(super::cloud_address(typed).unwrap(), "https://clinic.example.com", "{typed}");
        }
        assert_eq!(super::cloud_address("http://127.0.0.1:7431").unwrap(), "http://127.0.0.1:7431");
        assert!(super::cloud_address("my clinic").is_err());
        assert!(super::cloud_address("").is_err());
    }
}
