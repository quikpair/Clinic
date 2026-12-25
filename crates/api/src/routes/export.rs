//! The zip of Settings › Export data: made in a file of its own, taken once within ten minutes, then gone.

use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::Router;
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use clinicflow_store::repo::export;
use clinicflow_store::{Db, StoreError, now_ms, today};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use zip::write::SimpleFileOptions;

/// token → (file, name, ends at)
type Files = HashMap<String, (PathBuf, String, i64)>;

static READY: Mutex<Option<Files>> = Mutex::new(None);

const KEEP_MS: i64 = 10 * 60_000;

pub fn routes() -> Router<AppState> {
    Router::new().route("/exports/{token}", get(take))
}

/// Forget and remove what nobody took.
fn tidy(m: &mut Files) {
    m.retain(|_, (path, _, ends)| {
        let keep = *ends > now_ms();
        if !keep {
            let _ = std::fs::remove_file(path);
        }
        keep
    });
}

fn broken(e: impl std::fmt::Display) -> StoreError {
    tracing::warn!(error = %e, "data export not written");
    StoreError::Remote("The file could not be made. Try again.".into())
}

pub async fn make(db: &Db, slug: &str, sets: &[String]) -> ApiResult<String> {
    let path = std::env::temp_dir().join(format!("clinicflow-export-{}.zip", clinicflow_domain::new_id()));
    let done = write(db, sets, &path).await;
    if let Err(e) = done {
        let _ = std::fs::remove_file(&path);
        return Err(e.into());
    }
    offer(path, format!("clinicflow-{slug}-{}.zip", today()))
}

/// The address where a file just made can be taken, once.
pub(super) fn offer(path: PathBuf, name: String) -> ApiResult<String> {
    let token = format!("{:032x}{:032x}", rand::random::<u128>(), rand::random::<u128>());
    let mut ready = READY.lock().map_err(|_| ApiError::invalid("Try again"))?;
    let ready = ready.get_or_insert_default();
    tidy(ready);
    ready.insert(token.clone(), (path, name, now_ms() + KEEP_MS));
    Ok(format!("/api/exports/{token}"))
}

async fn write(db: &Db, sets: &[String], path: &std::path::Path) -> Result<(), StoreError> {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(open.open(path).map_err(broken)?));
    export::read(db, sets, |name, text| {
        if let Some(n) = name {
            zip.start_file(format!("{n}.csv"), SimpleFileOptions::default().large_file(true)).map_err(broken)?;
        }
        zip.write_all(text.as_bytes()).map_err(broken)
    })
    .await?;
    zip.finish().map_err(broken)?.flush().map_err(broken)
}

async fn take(Path(token): Path<String>) -> Result<Response, ApiError> {
    let found = READY.lock().ok().and_then(|mut m| {
        let m = m.get_or_insert_default();
        tidy(m);
        m.remove(&token)
    });
    let gone = || ApiError::new(StatusCode::NOT_FOUND, "not_found", "This file has been taken or has ended. Make it again in Settings, Export data.");
    let (path, name, _) = found.ok_or_else(gone)?;
    let bytes = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    let head = [
        (header::CONTENT_TYPE, if name.ends_with(".zip") { "application/zip" } else { "text/plain; charset=utf-8" }.to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    Ok((head, bytes.map_err(|_| gone())?).into_response())
}
