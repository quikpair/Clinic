//! Super admin API (doc 18), under `/api/platform`. Its own sign-in (`Authorization: Bearer platform.<token>`),
//! separate from clinic staff; every change is written to the super admin audit trail.

use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::addons::{self, Addon};
use clinicflow_store::plans::{self, Agreed, Plan};
use clinicflow_store::platform::{self, Admin, Place, SignedIn};
use clinicflow_store::repo::setup::Company;
use clinicflow_store::storage::{self, AccountIn};
use clinicflow_store::{help, repo::admin::usage};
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
    ("ai_connectors", "AI assistants"),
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
        .route("/platform/login/code", post(login_code))
        .route("/platform/two-step/start", post(two_step_start))
        .route("/platform/two-step/confirm", post(two_step_confirm))
        .route("/platform/two-step/off", post(two_step_off))
        .route("/platform/logout", post(logout))
        .route("/platform/me", get(me))
        .route("/platform/admins", get(admins).post(admin_add))
        .route("/platform/admins/{id}/{what}", post(admin_switch))
        .route("/platform/password", post(password))
        .route("/platform/overview", get(overview))
        .route("/platform/modules", get(modules))
        .route("/platform/companies", get(companies).post(create))
        .route("/platform/companies/{id}", get(company))
        .route("/platform/companies/{id}/status", post(set_status))
        .route("/platform/companies/{id}/modules", post(set_modules))
        .route("/platform/companies/{id}/plan", post(set_plan))
        .route("/platform/companies/{id}/help", post(open_to_help))
        .route("/platform/plans", get(plan_list).post(plan_add))
        .route("/platform/plans/{id}", post(plan_change))
        .route("/platform/addons", get(addon_list).post(addon_add))
        .route("/platform/addons/{id}", post(addon_change))
        .route("/platform/companies/{id}/addons", post(company_addon))
        .route("/platform/companies/{id}/addons/{row}/remove", post(company_addon_remove))
        .route("/platform/bills", get(bills))
        .route("/platform/bills/{id}/{what}", post(close_bill))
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
    let signed = platform::login(s.tenants.control(), &b.email, &b.password).await.map_err(|_| {
        super::account::platform_wait(&b.email, &h, true);
        ApiError::invalid("Wrong email or password")
    })?;
    Ok(Json(match signed {
        SignedIn::Yes(token, admin) => json!({"token": format!("platform.{token}"), "admin": admin}),
        SignedIn::Code(ticket) => json!({"two_step": ticket}),
    }))
}

#[derive(Deserialize)]
struct Code {
    ticket: String,
    code: String,
}

async fn login_code(State(s): State<AppState>, Json(b): Json<Code>) -> ApiResult<Json<Value>> {
    let (token, admin) = platform::login_code(s.tenants.control(), s.tenants.sealer(), &b.ticket, &b.code).await?;
    Ok(Json(json!({"token": format!("platform.{token}"), "admin": admin})))
}

#[derive(Deserialize)]
struct MyPassword {
    password: String,
}

async fn two_step_start(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<MyPassword>) -> ApiResult<Json<Value>> {
    let set = platform::two_step_start(s.tenants.control(), s.tenants.sealer(), &a.admin, &b.password).await?;
    Ok(Json(json!({"data": super::account::authenticator(&set)?})))
}

#[derive(Deserialize)]
struct FirstCode {
    code: String,
}

async fn two_step_confirm(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<FirstCode>) -> ApiResult<Json<Value>> {
    let codes = platform::two_step_confirm(s.tenants.control(), s.tenants.sealer(), &a.admin.id, &b.code).await?;
    Ok(Json(json!({"data": {"codes": codes}})))
}

async fn two_step_off(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<MyPassword>) -> ApiResult<Json<Value>> {
    platform::two_step_off(s.tenants.control(), &a.admin.id, &b.password).await?;
    Ok(Json(json!({"data": true})))
}

async fn admins(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": platform::admins(s.tenants.control()).await?})))
}

#[derive(Deserialize)]
struct NewAdmin {
    name: String,
    email: String,
    password: String,
}

async fn admin_add(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<NewAdmin>) -> ApiResult<Json<Value>> {
    let c = s.tenants.control();
    let id = platform::add_admin(c, &b.email, b.name.trim(), &b.password).await?;
    platform::audit(c, Some(&a.admin.id), "admin.add", None, b.name.trim()).await?;
    Ok(Json(json!({"data": {"id": id}})))
}

async fn admin_switch(State(s): State<AppState>, a: PlatformAuth, Path((id, what)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let on = match what.as_str() {
        "two-step-off" => {
            platform::two_step_reset(s.tenants.control(), &a.admin.id, &id).await?;
            return Ok(Json(json!({"data": true})));
        }
        "on" => true,
        "off" => false,
        _ => return Err(clinicflow_store::StoreError::NotFound.into()),
    };
    platform::switch_admin(s.tenants.control(), &a.admin.id, &id, on).await?;
    Ok(Json(json!({"data": true})))
}

#[derive(Deserialize)]
struct NewPassword {
    old: String,
    new: String,
}

async fn password(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<NewPassword>) -> ApiResult<Json<Value>> {
    platform::change_password(s.tenants.control(), &a.admin.id, &a.token, &b.old, &b.new).await?;
    Ok(Json(json!({"data": true})))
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
    let mut v = json!(s.tenants.overview().await?);
    v["backup_warning"] = json!(super::operations::backup_warning());
    Ok(Json(json!({"data": v})))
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
    let c = s.tenants.control();
    // A company whose database cannot be reached still shows, without its people and use.
    let inside = async {
        let db = s.tenants.db(&t).await?;
        Ok::<_, clinicflow_store::StoreError>((usage(&db).await?, help::people(&db).await?, clinicflow_store::sync::nodes(&db).await?))
    };
    let (used, people, pcs) = inside.await.map(|(u, p, n)| (Some(u), p, n)).unwrap_or_default();
    let (sub, bills) = (plans::of(c, &t).await?, plans::bills(c, Some(&id)).await?);
    Ok(Json(json!({"data": t, "audit": audit, "subscription": sub, "bills": bills, "usage": used, "people": people, "pcs": pcs})))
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
struct SetPlan {
    plan_id: String,
    price: i64,
    modules: Vec<String>,
    limits: plans::Limits,
    /// When the month ends, instead of now.
    #[serde(default)]
    later: bool,
}

async fn set_plan(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<SetPlan>) -> ApiResult<Json<Value>> {
    let agreed = Agreed { plan_id: b.plan_id, name: String::new(), price: b.price, modules: clean_modules(&b.modules)?, limits: b.limits };
    plans::put_on(&s.tenants, &id, &agreed, b.later, &a.admin.id).await?;
    Ok(Json(json!({"data": s.tenants.by_id(&id).await?})))
}

#[derive(Deserialize)]
struct Help {
    user_id: String,
    reason: String,
    #[serde(default)]
    change: bool,
}

async fn open_to_help(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<Help>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": {"code": help::ticket(&s.tenants, &a.admin, &id, &b.user_id, &b.reason, b.change).await?}})))
}

async fn plan_list(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": plans::list(s.tenants.control()).await?})))
}

async fn plan_save(s: &AppState, a: &PlatformAuth, id: Option<&str>, mut p: Plan) -> ApiResult<Json<Value>> {
    p.modules = clean_modules(&p.modules.split(',').filter(|m| !m.is_empty()).map(str::to_owned).collect::<Vec<_>>())?;
    Ok(Json(json!({"data": {"id": plans::save(s.tenants.control(), id, &p, &a.admin.id).await?}})))
}

async fn plan_add(State(s): State<AppState>, a: PlatformAuth, Json(p): Json<Plan>) -> ApiResult<Json<Value>> {
    plan_save(&s, &a, None, p).await
}

async fn plan_change(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(p): Json<Plan>) -> ApiResult<Json<Value>> {
    plan_save(&s, &a, Some(&id), p).await
}

async fn addon_list(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": addons::list(s.tenants.control()).await?})))
}

async fn addon_save(s: &AppState, a: &PlatformAuth, id: Option<&str>, x: Addon) -> ApiResult<Json<Value>> {
    if let Some(m) = x.gives.strip_prefix("module:") {
        clean_modules(&[m.to_owned()])?;
    }
    Ok(Json(json!({"data": {"id": addons::save(s.tenants.control(), id, &x, &a.admin.id).await?}})))
}

async fn addon_add(State(s): State<AppState>, a: PlatformAuth, Json(x): Json<Addon>) -> ApiResult<Json<Value>> {
    addon_save(&s, &a, None, x).await
}

async fn addon_change(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(x): Json<Addon>) -> ApiResult<Json<Value>> {
    addon_save(&s, &a, Some(&id), x).await
}

#[derive(Deserialize)]
struct Take {
    addon_id: String,
    #[serde(default = "one")]
    quantity: i64,
}

async fn company_addon(State(s): State<AppState>, a: PlatformAuth, Path(id): Path<String>, Json(b): Json<Take>) -> ApiResult<Json<Value>> {
    addons::add(&s.tenants, &id, &b.addon_id, b.quantity, &a.admin.id).await?;
    Ok(Json(json!({"data": true})))
}

async fn company_addon_remove(State(s): State<AppState>, a: PlatformAuth, Path((id, row)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    addons::remove(&s.tenants, &id, &row, &a.admin.id).await?;
    Ok(Json(json!({"data": true})))
}

async fn bills(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": plans::bills(s.tenants.control(), None).await?})))
}

#[derive(Deserialize)]
struct Close {
    #[serde(default)]
    reference: String,
}

async fn close_bill(State(s): State<AppState>, a: PlatformAuth, Path((id, what)): Path<(String, String)>, Json(b): Json<Close>) -> ApiResult<Json<Value>> {
    let status = match what.as_str() {
        "paid" => "paid",
        "cancel" => "cancelled",
        _ => return Err(clinicflow_store::StoreError::NotFound.into()),
    };
    // A link still open would let the company pay it a second time.
    s.payments.drop_company_link(&id).await?;
    if !plans::close_bill(s.tenants.control(), &id, status, &b.reference, Some(&a.admin.id)).await? {
        return Err(clinicflow_store::StoreError::Conflict("This bill is already closed".into()).into());
    }
    Ok(Json(json!({"data": true})))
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
