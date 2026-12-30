//! Settings for admins (mock-up docs/mockups/admin-setup.html): organisation, clinics with departments and rooms,
//! staff, roles and the plan. Company admins change everything; clinic admins their own clinics and staff.

use crate::error::ApiResult;
use crate::routes::platform::MODULES;
use crate::{ApiError, AppState, Auth};
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::plans;
use clinicflow_store::repo::admin::{self, Clinic, Department, Organisation, Room, Scope, StaffInput};
use clinicflow_store::repo::closures::{self, ClosureInput};
use clinicflow_store::repo::{activity, export, price_list};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/organisation", get(organisation).post(save_organisation))
        .route("/admin/clinics", get(clinics).post(new_clinic))
        .route("/admin/clinics/{id}", get(clinic).post(save_clinic))
        .route("/admin/clinics/{id}/departments", post(save_department))
        .route("/admin/clinics/{id}/rooms", post(save_room))
        .route("/admin/clinics/{id}/closures", get(closure_list).post(closure_add))
        .route("/admin/clinics/{id}/closures/preview", post(closure_preview))
        .route("/admin/clinics/{id}/closures/{cid}/remove", post(closure_remove))
        .route("/admin/staff", get(staff).post(new_staff))
        .route("/admin/staff/{id}", post(save_staff))
        .route("/admin/staff/{id}/access", post(access))
        .route("/admin/staff/{id}/password", post(password))
        .route("/admin/prices", get(prices).post(price_add))
        .route("/admin/prices/{id}", post(price_change))
        .route("/admin/activity", get(activity_list))
        .route("/admin/plan/bills/{id}/pay", post(pay_bill))
        .route("/admin/export", get(export_sets).post(export_make))
        .route("/admin/staff/{id}/two-step-off", post(two_step_off))
        .route("/admin/roles", get(roles))
        .route("/admin/roles/{key}", post(save_role))
        .route("/admin/plan", get(plan))
        .route("/admin/plan/request", post(plan_request))
}

/// A signed-in admin and what they may change.
pub struct Admin {
    pub a: Auth,
    pub scope: Scope,
}

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let a = Auth::from_request_parts(parts, state).await?;
        let scope = admin::scope(&a.db, &a.user.id).await?;
        if !scope.all && scope.clinics.is_empty() {
            return Err(ApiError::forbidden("Only an admin can open Settings"));
        }
        Ok(Admin { a, scope })
    }
}

impl Admin {
    pub(super) fn company(&self) -> Result<(), ApiError> {
        if self.scope.company_admin { Ok(()) } else { Err(ApiError::forbidden("Only a company admin can change this")) }
    }
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

async fn organisation(ad: Admin) -> ApiResult<Json<Value>> {
    ok(admin::organisation(&ad.a.db).await?)
}

async fn save_organisation(ad: Admin, Json(o): Json<Organisation>) -> ApiResult<Json<Value>> {
    ad.company()?;
    ok(admin::save_organisation(&ad.a.db, &o).await?)
}

async fn clinics(ad: Admin) -> ApiResult<Json<Value>> {
    ok(admin::clinics(&ad.a.db, &ad.scope).await?)
}

async fn clinic(ad: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !ad.scope.clinic(&id) {
        return Err(ApiError::forbidden("You can only open your own clinics"));
    }
    let db = &ad.a.db;
    ok(json!({
        "clinic": admin::clinic(db, &id).await?,
        "departments": admin::departments(db, &id).await?,
        "rooms": admin::rooms(db, &id).await?,
    }))
}

/// The plan has room for one more (nothing is checked without a plan).
pub(super) async fn room(s: &AppState, ad: &Admin, what: &str) -> Result<(), ApiError> {
    Ok(plans::room(s.tenants.control(), &ad.a.tenant, &ad.a.db, what).await?)
}

async fn new_clinic(State(s): State<AppState>, ad: Admin, Json(mut c): Json<Clinic>) -> ApiResult<Json<Value>> {
    c.id.clear();
    room(&s, &ad, "clinics").await?;
    ok(admin::save_clinic(&ad.a.db, &ad.scope, &c).await?)
}

async fn save_clinic(State(s): State<AppState>, ad: Admin, Path(id): Path<String>, Json(mut c): Json<Clinic>) -> ApiResult<Json<Value>> {
    c.id = id;
    if c.open && !admin::clinic(&ad.a.db, &c.id).await?.open {
        room(&s, &ad, "clinics").await?;
    }
    ok(admin::save_clinic(&ad.a.db, &ad.scope, &c).await?)
}

async fn save_department(ad: Admin, Path(id): Path<String>, Json(mut d): Json<Department>) -> ApiResult<Json<Value>> {
    d.clinic_id = id;
    ok(admin::save_department(&ad.a.db, &ad.scope, &d).await?)
}

async fn save_room(ad: Admin, Path(id): Path<String>, Json(mut r): Json<Room>) -> ApiResult<Json<Value>> {
    r.clinic_id = id;
    ok(admin::save_room(&ad.a.db, &ad.scope, &r).await?)
}

fn own_clinic(ad: &Admin, id: &str) -> Result<(), ApiError> {
    ad.a.module("booking")?;
    if ad.scope.clinic(id) { Ok(()) } else { Err(ApiError::forbidden("You can only change your own clinics")) }
}

async fn closure_list(ad: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    own_clinic(&ad, &id)?;
    ok(closures::list(&ad.a.db, &id).await?)
}

async fn closure_preview(ad: Admin, Path(id): Path<String>, Json(c): Json<ClosureInput>) -> ApiResult<Json<Value>> {
    own_clinic(&ad, &id)?;
    let bookings = closures::preview(&ad.a.db, &id, &c).await?;
    ok(json!({"bookings": bookings, "scans": closures::preview_scans(&ad.a.db, &id, &c).await?}))
}

async fn closure_add(ad: Admin, Path(id): Path<String>, Json(c): Json<ClosureInput>) -> ApiResult<Json<Value>> {
    own_clinic(&ad, &id)?;
    if c.cancel {
        ad.a.require(Permission::BookingsManage)?;
    }
    ok(closures::add(&ad.a.db, &id, &c, &ad.a.user.id).await?)
}

async fn closure_remove(ad: Admin, Path((id, cid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    own_clinic(&ad, &id)?;
    ok(closures::remove(&ad.a.db, &id, &cid).await?)
}

async fn staff(ad: Admin) -> ApiResult<Json<Value>> {
    ok(admin::staff(&ad.a.db, &ad.scope).await?)
}

async fn new_staff(State(st): State<AppState>, ad: Admin, Json(s): Json<StaffInput>) -> ApiResult<Json<Value>> {
    if !s.never_signs_in {
        room(&st, &ad, "staff").await?;
    }
    ok(admin::save_staff(&ad.a.db, &ad.scope, &ad.a.user.id, None, &s).await?)
}

async fn save_staff(State(st): State<AppState>, ad: Admin, Path(id): Path<String>, Json(s): Json<StaffInput>) -> ApiResult<Json<Value>> {
    let now = admin::staff_one(&ad.a.db, &ad.scope, &id).await?;
    if !s.never_signs_in && !now.can_sign_in && now.status == "active" {
        room(&st, &ad, "staff").await?;
    }
    ok(admin::save_staff(&ad.a.db, &ad.scope, &ad.a.user.id, Some(&id), &s).await?)
}

#[derive(Deserialize)]
struct Access {
    on: bool,
}

async fn access(State(s): State<AppState>, ad: Admin, Path(id): Path<String>, Json(b): Json<Access>) -> ApiResult<Json<Value>> {
    if b.on && admin::staff_one(&ad.a.db, &ad.scope, &id).await?.can_sign_in {
        room(&s, &ad, "staff").await?;
    }
    ok(admin::set_access(&ad.a.db, &ad.scope, &ad.a.user.id, &id, b.on).await?)
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

async fn password(ad: Admin, Path(id): Path<String>, Json(b): Json<Password>) -> ApiResult<Json<Value>> {
    admin::reset_password(&ad.a.db, &ad.scope, &id, &b.password).await?;
    ok(json!({"ok": true}))
}

async fn prices(ad: Admin) -> ApiResult<Json<Value>> {
    ok(json!({"services": price_list::list(&ad.a.db).await?, "clinics": admin::clinics(&ad.a.db, &ad.scope).await?}))
}

async fn price_save(ad: &Admin, id: Option<&str>, b: &price_list::ItemIn) -> ApiResult<Json<Value>> {
    let mut tx = ad.a.db.begin().await?;
    let id = price_list::save(&mut tx, &ad.scope, id, b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn price_add(ad: Admin, Json(b): Json<price_list::ItemIn>) -> ApiResult<Json<Value>> {
    price_save(&ad, None, &b).await
}

async fn price_change(ad: Admin, Path(id): Path<String>, Json(b): Json<price_list::ItemIn>) -> ApiResult<Json<Value>> {
    price_save(&ad, Some(&id), &b).await
}

/// The whole company's, so for its administrators only.
async fn activity_list(ad: Admin, Query(f): Query<activity::Filter>) -> ApiResult<Json<Value>> {
    ad.company()?;
    let kinds: Vec<Value> = activity::KINDS.iter().map(|k| json!({"key": k.0, "label": k.1})).collect();
    ok(json!({"entries": activity::list(&ad.a.db, &f).await?, "kinds": kinds, "page": activity::PAGE}))
}

/// They lost their phone: the password alone lets them in, until they turn it on again.
async fn two_step_off(ad: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    admin::staff_one(&ad.a.db, &ad.scope, &id).await?;
    clinicflow_store::repo::sign_in::remove(&ad.a.db, &id).await?;
    ok(json!({"ok": true}))
}

async fn roles(ad: Admin) -> ApiResult<Json<Value>> {
    ok(json!({
        "roles": admin::roles(&ad.a.db).await?,
        "permissions": admin::permission_list(),
        "mine": ad.a.user.permissions,
        "company_admin": ad.scope.company_admin,
    }))
}

#[derive(Deserialize)]
struct RoleBody {
    permissions: Vec<String>,
}

async fn save_role(ad: Admin, Path(key): Path<String>, Json(b): Json<RoleBody>) -> ApiResult<Json<Value>> {
    ok(admin::set_role(&ad.a.db, &ad.scope, &ad.a.user.permissions, &key, &b.permissions).await?)
}

async fn plan(State(s): State<AppState>, ad: Admin) -> ApiResult<Json<Value>> {
    ad.company()?;
    let t = &ad.a.tenant;
    let modules: Vec<Value> = MODULES.iter().map(|(k, label)| json!({"key": k, "label": label, "on": t.has_module(k)})).collect();
    s.payments.check_company_bills(Some(&t.id)).await?;
    let c = s.tenants.control();
    let sub = plans::of(c, t).await?;
    // Other plans only where ClinicFlow sells them: a clinic PC knows nothing of prices.
    let offered: Vec<_> = if sub.plan.is_some() { plans::list(c).await?.into_iter().filter(|p| p.is_public && p.is_active).collect() } else { vec![] };
    let extras: Vec<_> = if sub.plan.is_some() {
        clinicflow_store::addons::list(c)
            .await?
            .into_iter()
            .filter(|x| x.is_active == 1 && x.gives.strip_prefix("module:").is_none_or(|m| !t.has_module(m)))
            .map(|x| json!({"id": x.id, "name": x.name, "price": x.price}))
            .collect()
    } else {
        vec![]
    };
    ok(json!({
        "extras": extras,
        "subscription": sub,
        "offered": offered,
        "bills": plans::bills(c, Some(&t.id)).await?,
        "can_pay": s.payments.company_ready(),
        "modules": modules,
        "whatsapp_numbers_limit": t.whatsapp_numbers_limit,
        "usage": admin::usage(&ad.a.db).await?,
    }))
}

async fn pay_bill(State(s): State<AppState>, ad: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    ad.company()?;
    if plans::bill_by_id(s.tenants.control(), &id).await?.tenant_id != ad.a.tenant.id {
        return Err(clinicflow_store::StoreError::NotFound.into());
    }
    // The demo's link leads nowhere, so it is paid at once.
    if s.payments.practice() {
        s.payments.pretend_company(&id).await?;
        return ok(json!({"url": null}));
    }
    ok(json!({"url": s.payments.company_link(&id).await?}))
}

async fn export_sets(ad: Admin) -> ApiResult<Json<Value>> {
    ad.company()?;
    let sets = export::SETS.iter().filter(|s| s.module.is_none_or(|m| ad.a.tenant.has_module(m)));
    ok(sets.map(|s| json!({"key": s.key, "label": s.label})).collect::<Vec<_>>())
}

#[derive(Deserialize)]
struct Export {
    sets: Vec<String>,
}

/// Made now and given once by a link of its own; no copy stays on the server.
async fn export_make(ad: Admin, Json(b): Json<Export>) -> ApiResult<Json<Value>> {
    ad.company()?;
    let words: Vec<&str> = export::SETS.iter().filter(|s| b.sets.iter().any(|k| k == s.key)).map(|s| s.label).collect();
    let mut tx = ad.a.db.begin().await?;
    tx.log("data_exports", &ad.a.user.id, "make", &json!({"detail": words.join("; ")})).await?;
    tx.commit().await?;
    ok(json!({"url": super::export::make(&ad.a.db, &ad.a.tenant.slug, &b.sets).await?}))
}

#[derive(Deserialize)]
struct PlanRequest {
    #[serde(default)]
    note: String,
}

/// "Ask to change plan": a note for our team, in super admin's Activity.
async fn plan_request(State(s): State<AppState>, ad: Admin, Json(b): Json<PlanRequest>) -> ApiResult<Json<Value>> {
    ad.company()?;
    let note = b.note.trim();
    if note.is_empty() {
        return Err(ApiError::invalid("Write what you would like to change"));
    }
    let detail = format!("{} ({}): {}", ad.a.user.name, ad.a.user.email, note.chars().take(1000).collect::<String>());
    clinicflow_store::platform::audit(s.tenants.control(), None, "plan.change_requested", Some(&ad.a.tenant.id), &detail).await?;
    ok(json!({"ok": true}))
}
