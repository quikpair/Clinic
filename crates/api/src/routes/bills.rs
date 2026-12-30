//! Billing back office (mock-up docs/mockups/billing-desk.html, port step 7b): bills, void, refund, who owes what,
//! an account paying its bills, and one day's collections.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::{approvals, billing, bills, encounters, packages};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/billing/bills", get(list))
        .route("/billing/bills/{id}", get(bill))
        .route("/billing/bills/{id}/paper", get(paper))
        .route("/billing/bills/{id}/pay", post(pay))
        .route("/billing/bills/{id}/void", post(void))
        .route("/billing/bills/{id}/refund", post(refund))
        .route("/billing/outstanding", get(outstanding))
        .route("/billing/outstanding/{patient}/remind", post(remind))
        .route("/billing/accounts/{id}", get(account))
        .route("/billing/accounts/{id}/settle", post(settle))
        .route("/billing/collections", get(collections))
        .route("/billing/packages", get(package_list).post(package_add))
        .route("/billing/packages/clinics", get(package_clinics))
        .route("/billing/packages/{id}", post(package_save))
        .route("/billing/bills/{id}/refund-approvals", post(ask_approval))
        .route("/billing/refund-approvals", get(approval_list))
        .route("/billing/refund-approvals/limit", get(approval_limit).post(set_approval_limit))
        .route("/billing/refund-approvals/{id}/decide", post(decide))
        .route("/billing/refund-approvals/{id}/complete", post(complete))
        .route("/billing/refund-approvals/{id}/cancel", post(cancel))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn need(a: &Auth, p: Permission) -> Result<(), ApiError> {
    a.module("billing")?;
    a.require(p)
}

async fn list(a: Auth, Query(q): Query<bills::BillsQ>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::list(&a.db, &q).await?)
}

async fn bill(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::bill(&a.db, &id).await?)
}

/// The bill as it is printed. Whoever makes bills at a counter prints today's; the pharmacy only its own.
async fn paper(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if a.can(Permission::BillingReports) && a.module("billing").is_ok() {
        return ok(bills::paper(&a.db, &id, None, false).await?);
    }
    if a.can(Permission::InvoicesCreate) && a.module("billing").is_ok() {
        return ok(bills::paper(&a.db, &id, None, true).await?);
    }
    a.module("pharmacy")?;
    a.require(Permission::PharmacySell)?;
    ok(bills::paper(&a.db, &id, Some("pharmacy"), true).await?)
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn pay(a: Auth, Path(id): Path<String>, Json(p): Json<billing::PaymentIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsCollect)?;
    let mut tx = a.db.begin().await?;
    let paid = bills::collect(&mut tx, &id, &p, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"receipt_no": paid.receipt_no, "amount": paid.amount}))
}

async fn void(a: Auth, Path(id): Path<String>, Json(b): Json<Reason>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let mut tx = a.db.begin().await?;
    bills::void(&mut tx, &id, &b.reason).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn refund(a: Auth, Path(id): Path<String>, Json(b): Json<bills::RefundIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let limit = approvals::limit(&a.db).await?;
    if limit > 0 && b.amount > limit && !a.can(Permission::BillingApproveRefunds) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REFUND_APPROVAL_REQUIRED",
            format!("Refunds above {} need approval. Ask for approval.", clinicflow_domain::Paise(limit)),
        ));
    }
    let mut tx = a.db.begin().await?;
    let r = bills::refund(&mut tx, &id, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(r)
}

#[derive(Deserialize)]
struct Kind {
    #[serde(default)]
    kind: String,
}

async fn outstanding(a: Auth, Query(k): Query<Kind>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::outstanding(&a.db, &k.kind).await?)
}

/// A WhatsApp reminder of what the patient owes, at most once a day.
async fn remind(a: Auth, Path(patient): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(json!({"owed": bills::remind_dues(&a.db, &patient).await?}))
}

async fn account(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(bills::account(&a.db, &id).await?)
}

async fn settle(a: Auth, Path(id): Path<String>, Json(p): Json<billing::PaymentIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingCredit)?;
    let clinic = match a.user.clinic_id.clone() {
        Some(c) => c,
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first"))?,
    };
    let mut tx = a.db.begin().await?;
    let receipt_no = bills::settle(&mut tx, &id, &clinic, &p, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"receipt_no": receipt_no}))
}

#[derive(Deserialize)]
struct Day {
    #[serde(default)]
    day: Option<String>,
}

async fn collections(a: Auth, Query(d): Query<Day>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    let day = d.day.filter(|d| !d.is_empty()).unwrap_or_else(clinicflow_store::today);
    ok(bills::collections(&a.db, &day).await?)
}

// ---------------------------------------------------------------- health packages (port step 7d)

#[derive(Deserialize)]
struct Active {
    #[serde(default)]
    all: bool,
}

/// The counter lists active packages; Bills → Packages lists every one.
async fn package_list(a: Auth, Query(q): Query<Active>) -> ApiResult<Json<Value>> {
    a.module("billing")?;
    a.require(if q.all { Permission::BillingPackages } else { Permission::InvoicesCreate })?;
    let mut v = packages::list(&a.db, a.user.clinic_id.as_deref().filter(|_| !q.all)).await?;
    // An administrator of all clinics sees them all; the bill checks the visit's clinic.
    v.retain(|p| q.all || p.is_active);
    ok(v)
}

/// The clinics a package can be offered at.
async fn package_clinics(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingPackages)?;
    ok(json!(clinicflow_store::repo::reports::clinics(&a.db, &None).await?.clinics))
}

async fn package_add(a: Auth, Json(b): Json<packages::PackageIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingPackages)?;
    let mut tx = a.db.begin().await?;
    let id = packages::save(&mut tx, None, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

async fn package_save(a: Auth, Path(id): Path<String>, Json(b): Json<packages::PackageIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingPackages)?;
    let mut tx = a.db.begin().await?;
    packages::save(&mut tx, Some(&id), &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

// ---------------------------------------------------------------- refund approvals (port step 7d)

async fn ask_approval(a: Auth, Path(id): Path<String>, Json(b): Json<bills::RefundIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let mut tx = a.db.begin().await?;
    let r = approvals::request(&mut tx, &id, &b, &a.user.id).await?;
    tx.commit().await?;
    ok(json!({"id": r}))
}

async fn approval_list(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingApproveRefunds)?;
    ok(approvals::list(&a.db).await?)
}

async fn approval_limit(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingReports)?;
    ok(json!({"above": approvals::limit(&a.db).await?}))
}

#[derive(Deserialize)]
struct Limit {
    above: i64,
}

async fn set_approval_limit(a: Auth, Json(b): Json<Limit>) -> ApiResult<Json<Value>> {
    a.module("billing")?;
    if !a.user.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can change this"));
    }
    let mut tx = a.db.begin().await?;
    approvals::set_limit(&mut tx, b.above).await?;
    tx.commit().await?;
    ok(json!({"above": b.above}))
}

async fn decide(a: Auth, Path(id): Path<String>, Json(b): Json<approvals::Decision>) -> ApiResult<Json<Value>> {
    need(&a, Permission::BillingApproveRefunds)?;
    let mut tx = a.db.begin().await?;
    approvals::decide(&mut tx, &id, b.approve, b.note.as_deref(), &a.user.id, a.user.is_admin()).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}

async fn complete(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let mut tx = a.db.begin().await?;
    let r = approvals::complete(&mut tx, &id, &a.user.id).await?;
    tx.commit().await?;
    ok(r)
}

async fn cancel(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::PaymentsRefund)?;
    let mut tx = a.db.begin().await?;
    approvals::cancel(&mut tx, &id).await?;
    tx.commit().await?;
    ok(json!({"ok": true}))
}
