//! ABDM (port step 9f): the company's connection, a patient's ABHA, and the public address ABDM calls.

use super::fhir::origin;
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_abdm::service::MODULE;
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::abdm::{self, ConnectionIn};
use clinicflow_store::repo::{admin, patient_record};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/abdm", get(show).post(save))
        .route("/abdm/check", post(check))
        .route("/abdm/offer", post(offer))
        .route("/abdm/visits", get(visits))
        .route("/abdm/consents", get(consents))
        .route("/abdm/activity", get(activity))
        .route("/patients/{id}/abha", get(abha).post(link))
        .route("/patients/{id}/abha/remove", post(unlink))
        .route("/abdm/callbacks/{*path}", post(callback))
}

/// The company's own ABDM account: a company admin, and online (a clinic PC cannot be reached by ABDM).
async fn boss(a: &Auth) -> Result<(), ApiError> {
    a.module(MODULE)?;
    if !admin::scope(&a.db, &a.user.id).await?.company_admin {
        return Err(ApiError::forbidden("Only a company admin can connect ABDM"));
    }
    online(a).await
}

async fn online(a: &Auth) -> Result<(), ApiError> {
    if clinicflow_store::sync::is_node(&a.db).await? {
        return Err(ApiError::invalid("ABDM works in ClinicFlow online. Open it in a browser instead of this PC's app."));
    }
    Ok(())
}

async fn state(s: &AppState, a: &Auth, h: &HeaderMap) -> ApiResult<Json<Value>> {
    let c = abdm::connection(&a.db).await?;
    let facilities = c.as_ref().map(|c| c.by_clinic()).unwrap_or_default();
    let clinics: Vec<Value> =
        abdm::clinics(&a.db).await?.into_iter().map(|(id, name)| json!({"facility": facilities.get(&id), "id": id, "name": name})).collect();
    Ok(Json(json!({"data": {
        "practice": s.abdm.gateway.practice(), "address": format!("{}/api/abdm/callbacks", origin(h)), "connection": c, "clinics": clinics,
        "summary": abdm::summary(&a.db).await?,
    }})))
}

async fn show(State(s): State<AppState>, a: Auth, h: HeaderMap) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    state(&s, &a, &h).await
}

async fn save(State(s): State<AppState>, a: Auth, h: HeaderMap, Json(mut b): Json<ConnectionIn>) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    let clinics = abdm::clinics(&a.db).await?;
    b.facilities.retain(|id, _| clinics.iter().any(|c| c.0 == *id));
    s.abdm.save(&a.tenant, &a.db, b).await?;
    state(&s, &a, &h).await
}

async fn check(State(s): State<AppState>, a: Auth, h: HeaderMap) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    s.abdm.verify(&a.db).await?;
    state(&s, &a, &h).await
}

async fn offer(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    Ok(Json(json!({"data": {"sent": s.abdm.offer(&a.db, None, true).await?}})))
}

async fn visits(a: Auth) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    Ok(Json(json!({"data": abdm::visits(&a.db, None).await?})))
}

async fn consents(a: Auth) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    let now = clinicflow_store::now_ms();
    let list: Vec<Value> = abdm::consents(&a.db)
        .await?
        .into_iter()
        .map(|c| {
            let mut v = json!(c);
            v["visits"] = json!(c.covers().len());
            v["live"] = json!(c.refused(now).is_none());
            v
        })
        .collect();
    Ok(Json(json!({"data": list})))
}

async fn activity(a: Auth) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    Ok(Json(json!({"data": abdm::activity(&a.db).await?})))
}

// ---------------------------------------------------------------- a patient's ABHA

async fn abha(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.module(MODULE)?;
    a.require(Permission::PatientsView)?;
    let ready = abdm::connection(&a.db).await?.is_some_and(|c| c.status == "verified");
    let visits: Vec<Value> = abdm::visits(&a.db, Some(&id))
        .await?
        .iter()
        .map(|v| json!({"id": v.id, "display": v.display, "status": v.status, "last_error": v.last_error}))
        .collect();
    Ok(Json(json!({"data": {"abha": abdm::abha(&a.db, &id).await?, "ready": ready, "visits": visits}})))
}

#[derive(Deserialize)]
struct LinkBody {
    abha: String,
    #[serde(default)]
    confirm: bool,
}

async fn link(State(s): State<AppState>, a: Auth, Path(id): Path<String>, Json(b): Json<LinkBody>) -> ApiResult<Json<Value>> {
    a.module(MODULE)?;
    a.require(Permission::PatientsEdit)?;
    online(&a).await?;
    Ok(Json(json!({"data": s.abdm.link_patient(&a.db, &id, &b.abha, b.confirm, &a.user.id).await?})))
}

async fn unlink(State(s): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.module(MODULE)?;
    a.require(Permission::PatientsEdit)?;
    let id = patient_record::record(&a.db, &id).await?.patient.id;
    s.abdm.unlink_patient(&a.db, &id, &a.user.id).await?;
    Ok(Json(json!({"data": true})))
}

// ---------------------------------------------------------------- ABDM's calls

async fn callback(State(s): State<AppState>, Path(path): Path<String>, h: HeaderMap, body: String) -> Response {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok());
    let error = |status, message: &str| (status, Json(json!({"error": {"code": "ABDM-1001", "message": message}}))).into_response();
    let Ok(v) = serde_json::from_str::<Value>(&body) else { return error(StatusCode::BAD_REQUEST, "Not JSON") };
    let bearer = get("authorization").and_then(|a| a.strip_prefix("Bearer "));
    match s.abdm.receive(&path, get("x-hip-id"), bearer, get("request-id"), v).await {
        Ok(Some(true)) => StatusCode::ACCEPTED.into_response(),
        Ok(Some(false)) => error(StatusCode::UNAUTHORIZED, "Unauthorized"),
        Ok(None) => error(StatusCode::NOT_FOUND, "Not found"),
        Err(e) => {
            tracing::error!(error = %e, "ABDM call could not be kept");
            error(StatusCode::INTERNAL_SERVER_ERROR, "Try again")
        }
    }
}
