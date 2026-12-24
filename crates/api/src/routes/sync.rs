//! Sync endpoints (doc 03). In the cloud: a clinic PC connects with a clinic admin's sign-in, then pushes and pulls
//! with its own token (`Authorization: Bearer node.<slug>.<token>`). On the PC: the Cloud sync screen's status,
//! "Sync now" and the list of rows that need a person.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::repo::{auth, sign_in};
use clinicflow_store::sync::{self, Node, PullBody, PushBody};
use clinicflow_store::{Db, Tenant};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sync/connect", post(connect))
        .route("/sync/push", post(push))
        .route("/sync/pull", post(pull))
        .route("/sync/mrn-block", post(mrn_block))
        .route("/sync/pcs", get(pcs))
        .route("/sync/pcs/{id}/disconnect", post(disconnect))
        .route("/sync/status", get(status))
        .route("/sync/now", post(now))
        .route("/sync/issues/{id}/done", post(issue_done))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
}

/// A connected clinic PC, by its token.
pub struct Pc {
    pub tenant: Tenant,
    pub db: Db,
    pub node: Node,
}

impl FromRequestParts<AppState> for Pc {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let header = parts.headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let rest = header.strip_prefix("Bearer node.").ok_or_else(ApiError::unauthorized)?;
        let (slug, token) = rest.split_once('.').ok_or_else(ApiError::unauthorized)?;
        let tenant = state.tenants.by_slug(slug).await.map_err(|_| ApiError::unauthorized())?;
        crate::auth::open_for_staff(&tenant)?;
        let db = state.tenants.db(&tenant).await?;
        let node = sync::node_by_token(&db, token).await.map_err(|_| ApiError::unauthorized())?;
        Ok(Pc { tenant, db, node })
    }
}

#[derive(Deserialize)]
pub struct Connect {
    pub clinic: String,
    pub email: String,
    pub password: String,
    /// From the authenticator app, when two-step sign-in is on.
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
    pub device_id: String,
}

/// Cloud: connect a clinic PC. Only a company or clinic admin may.
async fn connect(State(s): State<AppState>, h: axum::http::HeaderMap, Json(b): Json<Connect>) -> ApiResult<Json<Value>> {
    let wrong = || ApiError::invalid("Wrong account, email or password");
    let tenant = s.tenants.by_slug(b.clinic.trim().to_lowercase().as_str()).await.map_err(|_| wrong())?;
    crate::auth::open_for_staff(&tenant)?;
    let db = s.tenants.db(&tenant).await?;
    let signed = sign_in::sign_in(&db, &b.email, &b.password, &super::account::from(&h), "sync-connect", "Clinic PC").await;
    let (session, user) = match signed.map_err(|e| super::account::wrong_or(e, "Wrong account, email or password"))? {
        sign_in::SignedIn::Yes(x) => *x,
        sign_in::SignedIn::Code(_) if b.code.trim().is_empty() => return Err(ApiError::invalid("Two-step sign-in is on: also enter the code from your app")),
        sign_in::SignedIn::Code(t) => sign_in::finish(&db, s.tenants.sealer(), &t, &b.code, "sync-connect", "Clinic PC").await?,
    };
    auth::logout(&db, &session).await?;
    if !user.is_admin() {
        return Err(ApiError::forbidden("Only a clinic admin can connect a PC"));
    }
    if b.device_id.trim().len() < 8 {
        return Err(ApiError::invalid("This PC sent no device id"));
    }
    let name = if b.name.trim().is_empty() { "Clinic PC" } else { b.name.trim() };
    let (node, token) = sync::register_node(&db, name, b.device_id.trim(), Some(&user.id)).await?;
    tracing::info!(company = %tenant.slug, pc = %node.code, "clinic PC connected");
    Ok(Json(json!({
        "code": node.code,
        "token": format!("node.{}.{}", tenant.slug, token),
        "company": {"slug": tenant.slug, "name": tenant.name, "modules": tenant.modules},
        "schema": sync::schema_version(),
    })))
}

async fn push(pc: Pc, Json(b): Json<PushBody>) -> ApiResult<Json<Value>> {
    let applied = sync::serve_push(&pc.db, &pc.node, &b).await?;
    Ok(Json(serde_json::to_value(applied).unwrap_or_default()))
}

async fn pull(pc: Pc, Json(b): Json<PullBody>) -> ApiResult<Json<Value>> {
    let reply = sync::serve_pull(&pc.db, &pc.node, &b).await?;
    Ok(Json(serde_json::to_value(reply).unwrap_or_default()))
}

async fn mrn_block(pc: Pc) -> ApiResult<Json<Value>> {
    let (first, last) = sync::reserve_mrn_block(&pc.db, sync::MRN_BLOCK).await?;
    tracing::info!(company = %pc.tenant.slug, pc = %pc.node.code, first, last, "MRN block reserved");
    Ok(Json(json!({"first": first, "last": last})))
}

fn admin(a: &Auth) -> Result<(), ApiError> {
    if a.is_admin() { Ok(()) } else { Err(ApiError::forbidden("Only a clinic admin can see this")) }
}

/// Cloud: the PCs connected to this company.
async fn pcs(a: Auth) -> ApiResult<Json<Value>> {
    admin(&a)?;
    Ok(Json(json!({"data": sync::nodes(&a.db).await?})))
}

async fn disconnect(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    sync::revoke_node(&a.db, &id).await?;
    Ok(Json(json!({"ok": true})))
}

/// PC: how sync is doing, for the Cloud sync screen.
pub async fn status_of(db: &Db) -> ApiResult<Value> {
    let st = |k: &'static str| async move { sync::state(db, k).await.ok().flatten().filter(|s| !s.is_empty()) };
    let num = |v: Option<String>| v.and_then(|s| s.parse::<i64>().ok());
    let cloud = st("cloud.url").await;
    Ok(json!({
        "connected": cloud.is_some(),
        "cloud": cloud,
        "code": st("node.code").await,
        "last_ok_at": num(st("last.ok_at").await),
        "error": st("last.error").await,
        "error_at": num(st("last.error_at").await),
        "mrn_left": if cloud.is_some() { Some(sync::mrn_left(db).await?) } else { None },
        "every_seconds": crate::sync::EVERY,
        "issues": sync::open_issues(db).await?,
    }))
}

async fn status(a: Auth) -> ApiResult<Json<Value>> {
    admin(&a)?;
    Ok(Json(status_of(&a.db).await?))
}

async fn now(State(s): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    admin(&a)?;
    let result = crate::sync::run_once(&s.tenants, &a.db).await;
    let mut out = status_of(&a.db).await?;
    if let Ok(Some(r)) = result {
        out["round"] = serde_json::to_value(r).unwrap_or_default();
    }
    Ok(Json(out))
}

async fn issue_done(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    admin(&a)?;
    sync::resolve_issue(&a.db, &id).await?;
    Ok(Json(json!({"ok": true})))
}
