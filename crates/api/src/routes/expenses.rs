//! Expenses (doc 14): what the clinic pays, now or later, monthly bills, approval of large ones, and the photo of a
//! bill. Petty cash from a drawer stays in `/drawer`.

use super::patients::{MIMES, file_link};
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::expenses::{self, Asked, ExpenseIn, MonthlyIn, Pay, Who};
use clinicflow_store::repo::patient_record::StoredFile;
use clinicflow_store::repo::{accounts, cash, reports};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MAX: usize = 20 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/expenses", get(board).post(add))
        .route("/expenses/setup", get(setup))
        .route("/expenses/settings", post(settings))
        .route("/expenses/monthly", get(monthly).post(save_monthly))
        .route("/expenses/from-move", post(from_move))
        .route("/expenses/{id}", post(change))
        .route("/expenses/{id}/pay", post(pay))
        .route("/expenses/{id}/decide", post(decide))
        .route("/expenses/{id}/cancel", post(cancel))
        .route("/expenses/{id}/photo", get(photo).post(photo_in))
        .layer(DefaultBodyLimit::max(MAX + 1024 * 1024))
}

fn ok(v: impl serde::Serialize) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

async fn who(a: &Auth) -> Result<Who, ApiError> {
    a.module("expenses")?;
    let approver = a.can(Permission::ExpensesApprove);
    if !approver {
        a.require(Permission::ExpensesCreate)?;
    }
    Ok(Who { id: a.user.id.clone(), clinics: reports::clinics_of(&a.db, &a.user.id).await?, approver })
}

async fn board(a: Auth, Query(q): Query<Asked>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    ok(expenses::board(&a.db, &w, &q).await?)
}

/// What the forms need: categories, clinics, accounts, names paid before.
async fn setup(a: Auth) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    let (categories, limit) = (expenses::categories(&mut tx).await?, expenses::limit(&mut tx).await?);
    let accounts: Vec<Value> = accounts::all(&mut tx).await?.into_iter().filter(|x| x.is_active == 1).map(|x| json!({"id": x.id, "name": x.name})).collect();
    tx.rollback().await?;
    let clinics = reports::clinics(&a.db, &w.clinics).await?.clinics;
    ok(json!({
        "categories": categories, "approve_above": limit, "accounts": accounts, "clinics": clinics, "payees": expenses::payees(&a.db).await?,
        "drawer": cash::current(&a.db, &a.user.id).await?.is_some(), "approver": w.approver, "admin": a.is_admin(), "clinic": a.user.clinic_id,
    }))
}

#[derive(Deserialize)]
struct SettingsIn {
    categories: Vec<String>,
    approve_above: i64,
}

async fn settings(a: Auth, Json(b): Json<SettingsIn>) -> ApiResult<Json<Value>> {
    who(&a).await?;
    if !a.is_admin() {
        return Err(ApiError::forbidden("Only an administrator can change this"));
    }
    let mut tx = a.db.begin().await?;
    expenses::set_categories(&mut tx, &b.categories).await?;
    expenses::set_limit(&mut tx, b.approve_above).await?;
    tx.commit().await?;
    ok(true)
}

async fn add(a: Auth, Json(b): Json<ExpenseIn>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    let e = expenses::add(&mut tx, &w, &b).await?;
    tx.commit().await?;
    ok(e)
}

async fn change(a: Auth, Path(id): Path<String>, Json(b): Json<ExpenseIn>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    let e = expenses::change(&mut tx, &w, &id, &b).await?;
    tx.commit().await?;
    ok(e)
}

async fn pay(a: Auth, Path(id): Path<String>, Json(b): Json<Pay>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    expenses::pay(&mut tx, &w, &id, &b).await?;
    tx.commit().await?;
    ok(true)
}

#[derive(Deserialize)]
struct Decide {
    yes: bool,
    #[serde(default)]
    reason: String,
}

async fn decide(a: Auth, Path(id): Path<String>, Json(b): Json<Decide>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    expenses::decide(&mut tx, &w, &id, b.yes, &b.reason).await?;
    tx.commit().await?;
    ok(true)
}

#[derive(Deserialize)]
struct Reason {
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(b): Json<Reason>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    expenses::cancel(&mut tx, &w, &id, &b.reason).await?;
    tx.commit().await?;
    ok(true)
}

async fn monthly(a: Auth) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    ok(expenses::monthly(&a.db, &w).await?)
}

async fn save_monthly(a: Auth, Json(b): Json<MonthlyIn>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mut tx = a.db.begin().await?;
    let id = expenses::save_monthly(&mut tx, &w, &b).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

#[derive(Deserialize)]
struct FromMove {
    move_id: String,
    clinic_id: String,
    category: String,
}

async fn from_move(a: Auth, Json(b): Json<FromMove>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    a.require(Permission::CashViewAll)?;
    let mut tx = a.db.begin().await?;
    let id = expenses::from_move(&mut tx, &w, &b.move_id, &b.clinic_id, &b.category).await?;
    tx.commit().await?;
    ok(json!({"id": id}))
}

/// The photo of the bill, as a link good for five minutes.
async fn photo(State(s): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let (d, path) = expenses::photo(&a.db, &w, &id).await?;
    file_link(&s, &a.tenant.slug, a.db.device_id(), d, path, "This photo was added on another computer and is not copied here yet").await
}

async fn photo_in(State(s): State<AppState>, a: Auth, Path(id): Path<String>, h: HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    let w = who(&a).await?;
    let mime = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_lowercase();
    let Some((_, ext)) = MIMES.iter().find(|(m, _)| *m == mime) else {
        return Err(ApiError::invalid("PDF or image only (JPG, PNG, WebP, HEIC)"));
    };
    if body.is_empty() || body.len() > MAX {
        return Err(ApiError::invalid("Choose a file of up to 20 MB"));
    }
    let doc = clinicflow_domain::new_id();
    let path = format!("{}/{doc}.{ext}", a.tenant.slug);
    let place =
        s.put_file(&a.tenant, &path, &body, &mime).await.map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", "Could not save the file"))?;
    let p = StoredFile {
        id: doc,
        disk: place.disk.clone(),
        node: a.db.device_id().to_owned(),
        path: path.clone(),
        original_name: format!("Bill.{ext}"),
        mime,
        size: body.len() as i64,
        checksum: hex::encode(Sha256::digest(&body)),
    };
    let kept = async {
        let mut tx = a.db.begin().await?;
        expenses::set_photo(&mut tx, &w, &id, &p).await?;
        tx.commit().await
    };
    if let Err(e) = kept.await {
        s.drop_file(&place.disk, &path, body.len() as i64).await;
        return Err(e.into());
    }
    ok(true)
}
