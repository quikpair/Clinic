//! Bring in lists from a CSV or Excel file (Settings › Import data, port step 9b). Administrators only, into a clinic of theirs.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::routing::post;
use axum::{Json, Router};
use clinicflow_store::repo::{admin, encounters, imports};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_BODY: usize = 8 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new().route("/imports", post(run)).route("/imports/excel", post(excel)).layer(DefaultBodyLimit::max(MAX_BODY))
}

/// An Excel file as text for `run`; nothing is kept. On a thread of its own: a broken file only loses that thread.
async fn excel(a: Auth, body: Bytes) -> ApiResult<Json<Value>> {
    if !a.user.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can import"));
    }
    let sheet = tokio::task::spawn_blocking(move || crate::excel::read(body.into()))
        .await
        .map_err(|_| ApiError::invalid("This Excel file could not be read. Save it as CSV UTF-8 and choose that file."))?
        .map_err(ApiError::invalid)?;
    Ok(Json(json!({"data": sheet})))
}

#[derive(Deserialize)]
struct In {
    list: String,
    text: String,
    columns: HashMap<String, usize>,
    #[serde(default)]
    clinic: Option<String>,
    /// false: check only.
    #[serde(default)]
    save: bool,
}

async fn run(a: Auth, Json(b): Json<In>) -> ApiResult<Json<Value>> {
    if !a.user.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can import"));
    }
    match b.list.as_str() {
        "medicines" | "suppliers" | "opening_stock" => a.module("pharmacy")?,
        "services" => a.module("billing")?,
        "lab_tests" => a.module("laboratory")?,
        "scans" => a.module("radiology")?,
        _ => {}
    }
    let scope = admin::scope(&a.db, &a.user.id).await?;
    let clinic = match b.clinic.filter(|c| !c.is_empty()).or_else(|| a.user.clinic_id.clone()) {
        Some(c) => c,
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first"))?,
    };
    if !scope.clinic(&clinic) {
        return Err(ApiError::forbidden("You can only import into your own clinics"));
    }
    let i = imports::Input { kind: &b.list, text: &b.text, columns: &b.columns, clinic_id: &clinic, user_id: &a.user.id, save: b.save };
    Ok(Json(json!({"data": imports::run(&a.db, &i).await?})))
}
