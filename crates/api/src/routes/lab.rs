//! Laboratory (mock-up docs/mockups/laboratory.html, port step 6a).

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{catalog as lists, encounters, lab, report_links};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/lab/catalog", get(catalog))
        .route("/lab/tests", get(tests).post(test_add))
        .route("/lab/tests/{id}", post(test_save))
        .route("/lab/rules", get(rules).post(save_rules))
        .route("/lab/worklist", get(worklist))
        .route("/lab/referring-doctors", get(referring))
        .route("/referring-doctors", get(referrers).post(referrer_add))
        .route("/referring-doctors/{id}", post(referrer_save))
        .route("/lab/orders", post(register))
        .route("/lab/orders/{id}", get(order))
        .route("/lab/orders/{id}/cancel", post(cancel))
        .route("/lab/orders/{id}/collect", post(collect))
        .route("/lab/orders/{id}/results", post(results))
        .route("/lab/orders/{id}/verify", post(verify))
        .route("/lab/orders/{id}/release", post(release))
        .route("/lab/orders/{id}/amend", post(amend))
        .route("/lab/specimens/{id}/reject", post(reject))
        .route("/lab/reports/{id}", get(report))
        .route("/lab/orders/{id}/share", get(shared).post(share).delete(unshare))
        .route("/shared-reports/{slug}", post(open_shared))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn bench(a: &Auth) -> Result<(), ApiError> {
    a.module("laboratory")?;
    a.require(Permission::LabWork)
}

fn verifier(a: &Auth) -> Result<(), ApiError> {
    a.module("laboratory")?;
    a.require(Permission::LabVerify)
}

/// The lab, or a doctor reading results.
fn reader(a: &Auth) -> Result<(), ApiError> {
    a.module("laboratory")?;
    if a.can(Permission::LabWork) || a.can(Permission::LabVerify) || a.can(Permission::EncountersFinish) || a.can(Permission::ClinicalDocuments) {
        Ok(())
    } else {
        Err(ApiError::forbidden("You cannot see lab work"))
    }
}

async fn catalog(a: Auth) -> ApiResult<Json<Value>> {
    reader(&a)?;
    let tests = lab::catalog(&a.db).await?;
    let out: Vec<Value> = tests
        .iter()
        .map(|t| {
            json!({"id": t.id, "code": t.code, "name": t.name, "category": t.category, "price": t.price, "is_panel": t.is_panel == 1,
                   "specimen_type": t.specimen_type, "container": t.container, "tat_hours": t.tat_hours})
        })
        .collect();
    ok(out)
}

fn keeper(a: &Auth) -> Result<(), ApiError> {
    a.module("laboratory")?;
    a.require(Permission::LabCatalog)
}

/// The list as its editor sees it.
async fn tests(a: Auth) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(lists::tests(&a.db).await?)
}

async fn test_add(a: Auth, Json(t): Json<lists::TestInput>) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(json!({"id": lists::save_test(&a.db, None, &t).await?}))
}

async fn test_save(a: Auth, Path(id): Path<String>, Json(t): Json<lists::TestInput>) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(json!({"id": lists::save_test(&a.db, Some(&id), &t).await?}))
}

#[derive(Deserialize)]
struct Rules {
    second_verifier: bool,
}

async fn rules(a: Auth) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(json!({"second_verifier": lab::second_verifier(&a.db).await?}))
}

async fn save_rules(a: Auth, Json(r): Json<Rules>) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    if !a.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can change this"));
    }
    lab::set_second_verifier(&a.db, r.second_verifier).await?;
    ok(json!({"second_verifier": r.second_verifier}))
}

#[derive(Deserialize)]
struct Wl {
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    search: Option<String>,
}

async fn worklist(a: Auth, Query(q): Query<Wl>) -> ApiResult<Json<Value>> {
    if !(a.can(Permission::LabWork) || a.can(Permission::LabVerify)) {
        return Err(ApiError::forbidden("You cannot see the lab work queue"));
    }
    a.module("laboratory")?;
    let stage = q.stage.as_deref().unwrap_or("collect");
    let (counts, cards) = lab::worklist(&a.db, stage, q.search.as_deref()).await?;
    let stages: Vec<Value> =
        lab::STAGES.iter().map(|(k, label)| json!({"key": k, "label": label, "count": counts.iter().find(|c| c.0 == *k).map(|c| c.1).unwrap_or(0)})).collect();
    Ok(Json(json!({"data": cards, "stages": stages})))
}

/// Lab and scans share one list, so whoever keeps the tests or the scans keeps it.
fn list_keeper(a: &Auth) -> Result<(), ApiError> {
    keeper(a).or_else(|_| super::radiology::keeper(a))
}

async fn referrers(a: Auth) -> ApiResult<Json<Value>> {
    list_keeper(&a)?;
    ok(lab::referrers(&a.db).await?)
}

async fn referrer_add(a: Auth, Json(r): Json<lab::ReferrerInput>) -> ApiResult<Json<Value>> {
    list_keeper(&a)?;
    ok(json!({"id": lab::save_referrer(&a.db, None, &r).await?}))
}

async fn referrer_save(a: Auth, Path(id): Path<String>, Json(r): Json<lab::ReferrerInput>) -> ApiResult<Json<Value>> {
    list_keeper(&a)?;
    ok(json!({"id": lab::save_referrer(&a.db, Some(&id), &r).await?}))
}

async fn referring(a: Auth) -> ApiResult<Json<Value>> {
    bench(&a)?;
    ok(lab::referring_doctors(&a.db).await?)
}

async fn register(State(s): State<AppState>, a: Auth, Json(n): Json<lab::NewOrder>) -> ApiResult<Json<Value>> {
    bench(&a)?;
    if n.payment.is_some() {
        a.require(Permission::PaymentsCollect)?;
    }
    let clinic = match a.user.clinic_id.clone() {
        Some(c) => c,
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first"))?,
    };
    let mut tx = a.db.begin().await?;
    let out = lab::register(&mut tx, &n, &a.user.id, &clinic, a.can(Permission::InvoicesDiscountAny), s.max_discount_pct).await?;
    tx.commit().await?;
    ok(out)
}

async fn order(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    ok(lab::order(&a.db, &id).await?)
}

async fn collect(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    bench(&a)?;
    ok(lab::collect(&a.db, &id, Some(&a.user.id)).await?)
}

#[derive(Deserialize)]
struct Reason {
    reason: String,
}

async fn reject(a: Auth, Path(id): Path<String>, Json(r): Json<Reason>) -> ApiResult<Json<Value>> {
    bench(&a)?;
    lab::reject(&a.db, &id, &r.reason, Some(&a.user.id)).await?;
    ok(json!({"rejected": true}))
}

#[derive(Deserialize)]
struct Values {
    values: Vec<lab::ResultIn>,
}

async fn results(a: Auth, Path(id): Path<String>, Json(v): Json<Values>) -> ApiResult<Json<Value>> {
    bench(&a)?;
    ok(lab::save_results(&a.db, &id, &v.values, Some(&a.user.id)).await?)
}

async fn verify(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    verifier(&a)?;
    ok(lab::verify(&a.db, &id, &a.user.id).await?)
}

#[derive(Deserialize, Default)]
struct Release {
    #[serde(default)]
    conclusion: Option<String>,
}

async fn release(a: Auth, Path(id): Path<String>, Json(r): Json<Release>) -> ApiResult<Json<Value>> {
    verifier(&a)?;
    ok(lab::release(&a.db, &id, r.conclusion.as_deref(), Some(&a.user.id)).await?)
}

#[derive(Deserialize)]
struct Amend {
    values: Vec<lab::ResultIn>,
    reason: String,
}

async fn amend(a: Auth, Path(id): Path<String>, Json(m): Json<Amend>) -> ApiResult<Json<Value>> {
    verifier(&a)?;
    ok(lab::amend(&a.db, &id, &m.values, &m.reason, &a.user.id).await?)
}

#[derive(Deserialize)]
struct Why {
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(w): Json<Why>) -> ApiResult<Json<Value>> {
    bench(&a)?;
    lab::cancel(&a.db, &id, &w.reason).await?;
    ok(json!({}))
}

/// How many links to this report still work.
async fn shared(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    ok(json!({"working": report_links::working(&a.db, &id).await?}))
}

/// A private link to give to the patient: 7 days, always the newest report.
async fn share(State(s): State<AppState>, a: Auth, h: axum::http::HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    if clinicflow_store::sync::is_node(&a.db).await? {
        return Err(
            clinicflow_store::StoreError::Conflict("Share it from ClinicFlow online: a link made on this PC would not open outside the clinic".into()).into()
        );
    }
    let l = report_links::make(&a.db, &id, &a.user.id).await?;
    let base = s.whatsapp.public_url().map(str::to_owned).unwrap_or_else(|| super::fhir::origin(&h));
    ok(json!({"url": format!("{base}/r/{}#{}", a.tenant.slug, l.token), "expires_at": l.expires_at}))
}

async fn unshare(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    report_links::stop(&a.db, &id, &a.user.id).await?;
    ok(json!({}))
}

#[derive(Deserialize)]
struct SharedCode {
    code: String,
}

/// The patient opens the link: no sign-in.
async fn open_shared(State(s): State<AppState>, Path(slug): Path<String>, Json(b): Json<SharedCode>) -> ApiResult<Json<Value>> {
    let ended = || ApiError::new(axum::http::StatusCode::NOT_FOUND, "not_found", "This link has ended. Ask the clinic for a new one.");
    let (t, db) = super::bookings::company_any(&s, &slug, "laboratory").await.map_err(|_| ended())?;
    let report = report_links::open(&db, &b.code).await.map_err(|_| ended())?;
    ok(json!({"clinic": t.name, "report": report}))
}

/// A given report as it was printed.
async fn report(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    ok(lab::printed(&a.db, &id).await?)
}
