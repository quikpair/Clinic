//! Staff tasks, for everyone who signs in: `/tasks`.

use super::cash::clinic_of;
use crate::error::ApiResult;
use crate::{AppState, Auth};
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::tasks::{self, NewTask};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new().route("/tasks", get(list).post(add)).route("/tasks/due", get(due)).route("/tasks/options", get(options)).route("/tasks/{id}/done", post(done))
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    show: String,
}

async fn list(a: Auth, Query(w): Query<Which>) -> ApiResult<Json<Value>> {
    let see = a.can(Permission::PatientsView);
    Ok(Json(json!({"data": tasks::list(&a.db, &a.user.id, &w.show, see).await?})))
}

async fn due(a: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": tasks::due(&a.db, &a.user.id).await?})))
}

async fn options(a: Auth) -> ApiResult<Json<Value>> {
    let clinic = clinic_of(&a).await?;
    Ok(Json(json!({"data": tasks::options(&a.db, &clinic).await?, "patients": a.can(Permission::PatientsView)})))
}

async fn add(a: Auth, Json(t): Json<NewTask>) -> ApiResult<Json<Value>> {
    if t.patient_id.as_deref().is_some_and(|p| !p.is_empty()) {
        a.require(Permission::PatientsView)?;
    }
    let clinic = clinic_of(&a).await?;
    Ok(Json(json!({"data": {"id": tasks::add(&a.db, &clinic, &t, &a.user.id).await?}})))
}

async fn done(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    tasks::done(&a.db, &id, &a.user.id).await?;
    Ok(Json(json!({"data": true})))
}
