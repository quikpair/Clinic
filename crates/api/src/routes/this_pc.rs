//! This computer, when it is a clinic PC with the desktop app: its own backup, whether other devices in the clinic may
//! use it, and finding such a PC on the clinic network. None of it exists on ClinicFlow online.

use super::admin::Admin;
use super::operations::data;
use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::backup::{self, PlanInput};
use clinicflow_store::{StoreError, sync};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/this-pc", get(status))
        .route("/this-pc/backup", post(save))
        .route("/this-pc/backup/now", post(back_up))
        .route("/this-pc/network", post(network))
        .route("/nearby", get(nearby))
        .route("/setup/restore", post(restore).layer(DefaultBodyLimit::disable()))
}

fn on_pc(s: &AppState) -> Result<(), ApiError> {
    if s.first_run_setup { Ok(()) } else { Err(StoreError::NotFound.into()) }
}

/// The desktop app looks for this file when it starts.
fn lan_file(s: &AppState) -> PathBuf {
    data(s).join("hub-lan")
}

/// This computer's address on the clinic network. Nothing is sent: the system only picks the way out.
fn address() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.255.255:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| format!("http://{ip}:7420"))
}

async fn status(State(s): State<AppState>, ad: Admin) -> ApiResult<Json<Value>> {
    on_pc(&s)?;
    ad.company()?;
    let own = data(&s).join("backups");
    Ok(Json(json!({
        "connected": sync::is_node(&ad.a.db).await?,
        "backup": backup::plan(&ad.a.db).await?,
        "own_folder": own.to_string_lossy(),
        "network": lan_file(&s).exists(),
        "address": address(),
    })))
}

async fn alone(ad: &Admin) -> ApiResult<()> {
    if sync::is_node(&ad.a.db).await? {
        return Err(ApiError::invalid("This PC is connected to ClinicFlow online, which keeps the backups"));
    }
    Ok(())
}

async fn save(State(s): State<AppState>, ad: Admin, Json(p): Json<PlanInput>) -> ApiResult<Json<Value>> {
    on_pc(&s)?;
    ad.company()?;
    alone(&ad).await?;
    let own = data(&s).join("backups");
    if own == std::path::Path::new(p.folder.trim()) {
        std::fs::create_dir_all(&own).map_err(|_| ApiError::invalid("The folder could not be made"))?;
    }
    Ok(Json(serde_json::to_value(backup::save_plan(&ad.a.db, s.tenants.sealer(), &p).await?).unwrap_or_default()))
}

async fn back_up(State(s): State<AppState>, ad: Admin) -> ApiResult<Json<Value>> {
    on_pc(&s)?;
    ad.company()?;
    alone(&ad).await?;
    let plan = backup::run(&s.tenants, &ad.a.tenant, &s.files_dir, false).await?;
    Ok(Json(serde_json::to_value(plan).unwrap_or_default()))
}

#[derive(Deserialize)]
struct Network {
    on: bool,
}

async fn network(State(s): State<AppState>, ad: Admin, Json(b): Json<Network>) -> ApiResult<Json<Value>> {
    on_pc(&s)?;
    ad.company()?;
    let file = lan_file(&s);
    let done = if b.on {
        std::fs::write(&file, "")
    } else if file.exists() {
        std::fs::remove_file(&file)
    } else {
        Ok(())
    };
    done.map_err(|_| ApiError::invalid("This could not be saved on this computer"))?;
    Ok(Json(json!({"network": b.on})))
}

/// First run: bring the clinic back from a backup file, sent as it is. The password is in a header, as hex.
async fn restore(State(s): State<AppState>, h: HeaderMap, body: Body) -> ApiResult<Json<Value>> {
    use tokio::io::AsyncWriteExt;
    let _one = super::setup::ONE_AT_A_TIME.lock().await;
    if !super::setup::needed(&s).await? {
        return Err(StoreError::Conflict("This computer already has a clinic. A backup is restored on a computer without one.".into()).into());
    }
    let password = h.get("x-backup-password").and_then(|v| hex::decode(v.as_bytes()).ok());
    let password = password.and_then(|p| String::from_utf8(p).ok()).filter(|p| !p.is_empty()).ok_or_else(|| ApiError::invalid("Enter the backup password"))?;
    let path = data(&s).join(format!("restore-{}.part", clinicflow_store::now_ms()));
    let failed = |_| ApiError::invalid("The backup file could not be read. Is there room on this computer?");
    let work = async {
        let mut f = tokio::fs::File::create(&path).await.map_err(failed)?;
        let mut from = tokio_util::io::StreamReader::new(futures_util::TryStreamExt::map_err(body.into_data_stream(), std::io::Error::other));
        tokio::io::copy(&mut from, &mut f).await.map_err(failed)?;
        f.flush().await.map_err(failed)?;
        Ok::<_, ApiError>(backup::restore(&s.tenants, &s.files_dir, &path, &password, &clinicflow_store::platform::Place::OurServer).await?)
    };
    let made = work.await;
    let _ = tokio::fs::remove_file(&path).await;
    let t = made?;
    tracing::info!(company = %t.slug, "clinic restored from a backup");
    Ok(Json(json!({"clinic": t.slug, "name": t.name})))
}

/// Desktop app: the daily backup, looked at every half hour while the app is open.
pub async fn backups_forever(tenants: clinicflow_store::Tenants, files: PathBuf) {
    loop {
        tokio::time::sleep(Duration::from_secs(1800)).await;
        for t in tenants.all_active().await.unwrap_or_default() {
            let Ok(db) = tenants.db(&t).await else { continue };
            if backup::due(&db).await.unwrap_or(false)
                && let Err(e) = backup::run(&tenants, &t, &files, true).await
            {
                tracing::warn!(error = %e, "daily backup not made");
            }
        }
    }
}

// ---------------------------------------------------------------- the clinic network

const SERVICE: &str = "_clinicflow._tcp.local.";

/// Tell the clinic network that this PC can be used, for as long as the app is open.
pub fn announce(name: &str, port: u16) -> Option<mdns_sd::ServiceDaemon> {
    let d = mdns_sd::ServiceDaemon::new().ok()?;
    let id = clinicflow_domain::new_id();
    let host = format!("clinicflow-{}.local.", &id[id.len() - 8..]);
    let info = mdns_sd::ServiceInfo::new(SERVICE, name, &host, "", port, &[("name", name)][..]).ok()?.enable_addr_auto();
    d.register(info).ok()?;
    Some(d)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Near {
    pub name: String,
    pub address: String,
}

/// PCs in the clinic that let others use them, found within about two seconds.
pub async fn look_around() -> Vec<Near> {
    let Ok(d) = mdns_sd::ServiceDaemon::new() else { return vec![] };
    let mut found = BTreeMap::new();
    if let Ok(events) = d.browse(SERVICE) {
        let end = tokio::time::Instant::now() + Duration::from_millis(2500);
        while let Ok(Ok(e)) = tokio::time::timeout_at(end, events.recv_async()).await {
            if let mdns_sd::ServiceEvent::ServiceResolved(i) = e
                && let Some(ip) = i.get_addresses_v4().into_iter().find(|ip| !ip.is_loopback())
            {
                let name = i.get_property_val_str("name").unwrap_or("Clinic PC").chars().take(60).collect();
                found.insert(i.get_fullname().to_owned(), Near { name, address: format!("http://{ip}:{}", i.get_port()) });
            }
        }
    }
    let _ = d.shutdown();
    found.into_values().collect()
}

/// For "Change server" on this computer's own sign-in screen.
async fn nearby(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    on_pc(&s)?;
    Ok(Json(json!({"data": look_around().await})))
}
