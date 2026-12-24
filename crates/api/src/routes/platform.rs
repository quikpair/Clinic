//! Super admin API (doc 18), under `/api/platform`. Its own sign-in (`Authorization: Bearer platform.<token>`),
//! separate from clinic staff; every change is written to the super admin audit trail.

use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::platform::{self, Admin, Place};
use clinicflow_store::repo::setup::Company;
use clinicflow_store::storage::{self, AccountIn};
use serde::Deserialize;
use serde_json::{Value, json};

/// Modules a company can have (the clinic app checks them in the service, API and screens).
pub const MODULES: &[(&str, &str)] = &[
    ("booking", "Booking"),
    ("reception", "Reception"),
    ("billing", "Billing"),
    ("pharmacy", "Pharmacy"),
    ("laboratory", "Laboratory"),
    ("radiology", "Radiology"),
    ("whatsapp", "WhatsApp"),
    ("patient_portal", "Patient portal"),
    ("interoperability", "Data sharing (FHIR)"),
    ("abdm", "ABHA and health records (ABDM)"),
    ("hrm", "HRM"),
    ("expenses", "Expenses"),
];

/// The signed-in super admin.
pub struct PlatformAuth {
    pub admin: Admin,
    pub token: String,
}

impl FromRequestParts<AppState> for PlatformAuth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let header = parts.headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let token = header.strip_prefix("Bearer platform.").ok_or_else(ApiError::unauthorized)?;
        let admin = platform::admin_by_token(state.tenants.control(), token).await.map_err(|_| ApiError::unauthorized())?;
        Ok(PlatformAuth { admin, token: token.to_owned() })
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/platform/login", post(login))
        .route("/platform/logout", post(logout))
        .route("/platform/me", get(me))
        .route("/platform/overview", get(overview))
        .route("/platform/modules", get(modules))
        .route("/platform/companies", get(companies).post(create))
        .route("/platform/companies/{id}", get(company))
        .route("/platform/companies/{id}/status", post(set_status))
        .route("/platform/companies/{id}/modules", post(set_modules))
        .route("/platform/companies/{id}/move", post(move_out))
        .route("/platform/companies/{id}/remove-old-copy", post(remove_old_copy))
        .route("/platform/databases/check", post(check))
        .route("/platform/audit", get(audit))
        .route("/platform/storage", get(storage_list).post(storage_add))
        .route("/platform/storage/{id}", post(storage_change))
        .route("/platform/storage/{id}/test", post(storage_test))
        .route("/platform/storage/{id}/switch", post(storage_switch))
        .route("/platform/storage/{id}/remove", post(storage_remove))
}

#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
}

async fn login(State(s): State<AppState>, h: axum::http::HeaderMap, Json(b): Json<Login>) -> ApiResult<Json<Value>> {
    if super::account::platform_wait(&b.email, &h, false) {
        return Err(ApiError::new(axum::http::StatusCode::CONFLICT, "conflict", "Too many wrong tries. Wait 5 minutes and try again."));
    }
    let (token, admin) = platform::login(s.tenants.control(), &b.email, &b.password).await.map_err(|_| {
        super::account::platform_wait(&b.email, &h, true);
        ApiError::invalid("Wrong email or password")
    })?;
    Ok(Json(json!({"token": format!("platform.{token}"), "admin": admin})))
}

async fn logout(State(s): State<AppState>, a: PlatformAuth) -> ApiResult<Json<Value>> {
    platform::logout(s.tenants.control(), &a.token).await?;
    Ok(Json(json!({"ok": true})))
}

async fn me(State(s): State<AppState>, a: PlatformAuth) -> Json<Value> {
    let places = s.tenants.places();
    Json(json!({"admin": a.admin, "places": {"shared": places.shared.is_some(), "our_server": places.server.is_some()}}))
}

async fn overview(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": s.tenants.overview().await?})))
}

async fn modules(_a: PlatformAuth) -> Json<Value> {
    Json(json!({"data": MODULES.iter().map(|(k, l)| json!({"key": k, "label": l})).collect::<Vec<_>>()}))
}

async fn companies(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": s.tenants.list().await?})))
}

fn clean_modules(list: &[String]) -> ApiResult<String> {
    if let Some(bad) = list.iter().find(|m| !MODULES.iter().any(|(k, _)| k == m)) {
        return Err(ApiError::invalid(format!("Unknown module {bad}")));
    }
    Ok(MODULES.iter().filter(|(k, _)| list.iter().any(|m| m == k)).map(|(k, _)| *k).collect::<Vec<_>>().join(","))
}

#[derive(Deserialize)]
struct NewCompany {
    slug: String,
    modules: Vec<String>,
    #[serde(default = "one")]
    whatsapp_numbers_limit: i64,
    place: Place,
    company: Company,
}

fn one() -> i64 {
    1
}

async fn create(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<NewCompany>) -> ApiResult<Json<Value>> {
    let modules = clean_modules(&b.modules)?;
    let t = s.tenants.create_company(b.slug.trim(), &modules, b.whatsapp_numbers_limit.clamp(0, 50), &b.place, &b.company, Some(&a.admin.id)).await?;
    Ok(Json(json!({"data": t})))
}

async fn company(State(s): State<AppState>, _a: PlatformAuth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let t = s.tenants.by_id(&id).await?;
    let audit = platform::audit_list(s.tenants.control(), Some(&id), 30).await?;
    Ok(Json(json!({"data": t, "audit": audit})))
}

#[derive(Deserialize)]
struct Status {
    status: String,
}

async fn set_status(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<Status>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": s.tenants.set_status(&id, &b.status, Some(&a.admin.id)).await?})))
}

#[derive(Deserialize)]
struct Modules {
    modules: Vec<String>,
}

async fn set_modules(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<Modules>) -> ApiResult<Json<Value>> {
    let modules = clean_modules(&b.modules)?;
    Ok(Json(json!({"data": s.tenants.set_modules(&id, &modules, Some(&a.admin.id)).await?})))
}

#[derive(Deserialize)]
struct Move {
    place: Place,
}

async fn move_out(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<Move>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": s.tenants.move_to_own(&id, &b.place, Some(&a.admin.id)).await?})))
}

async fn remove_old_copy(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": s.tenants.remove_old_copy(&id, Some(&a.admin.id)).await?})))
}

#[derive(Deserialize)]
struct Check {
    url: String,
}

async fn check(_a: PlatformAuth, Json(b): Json<Check>) -> Json<Value> {
    Json(json!({"data": platform::check_database(b.url.trim()).await}))
}

async fn audit(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": platform::audit_list(s.tenants.control(), None, 100).await?})))
}

// ---------------------------------------------------------------- file storage (port step 9d)

async fn storage_list(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    let companies: Vec<Value> = s.tenants.list().await?.into_iter().map(|t| json!({"id": t.id, "name": t.name})).collect();
    Ok(Json(json!({"data": {"accounts": storage::list(s.tenants.control()).await?, "companies": companies}})))
}

/// Save, then try it at once, so a wrong key shows now and not at the next upload.
async fn tried(s: &AppState, id: String) -> ApiResult<Json<Value>> {
    let problem = s.test_storage(&id).await.err();
    Ok(Json(json!({"data": {"id": id, "problem": problem}})))
}

async fn storage_add(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<AccountIn>) -> ApiResult<Json<Value>> {
    let id = storage::save(s.tenants.control(), s.tenants.sealer(), None, &b, &a.admin.id).await?;
    tried(&s, id).await
}

async fn storage_change(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<AccountIn>) -> ApiResult<Json<Value>> {
    storage::save(s.tenants.control(), s.tenants.sealer(), Some(&id), &b, &a.admin.id).await?;
    tried(&s, id).await
}

async fn storage_test(State(s): State<AppState>, _a: PlatformAuth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    tried(&s, id).await
}

#[derive(Deserialize)]
struct On {
    on: bool,
}

async fn storage_switch(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<On>) -> ApiResult<Json<Value>> {
    storage::switch(s.tenants.control(), &id, b.on, &a.admin.id).await?;
    Ok(Json(json!({"data": true})))
}

async fn storage_remove(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    storage::remove(s.tenants.control(), &id, &a.admin.id).await?;
    Ok(Json(json!({"data": true})))
}
