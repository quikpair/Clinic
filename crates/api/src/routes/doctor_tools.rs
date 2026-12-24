//! Favourite prescriptions, order sets and extra note forms (mock-up docs/mockups/doctor-tools.html).

use super::admin::Admin;
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::Path;
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::doctor_tools::{self as tools, Form, OrderSet};
use clinicflow_store::repo::encounters::MedicineIn;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/doctor-tools", get(all))
        .route("/doctor-tools/favourites", post(save_favourite))
        .route("/doctor-tools/favourites/{id}/remove", post(remove_favourite))
        .route("/admin/order-sets", get(sets).post(add_set))
        .route("/admin/order-sets/{id}", post(save_set))
        .route("/admin/note-forms", get(forms).post(add_form))
        .route("/admin/note-forms/{id}", post(save_form))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn doctor(a: &Auth) -> Result<(), ApiError> {
    a.module("reception")?;
    a.require(Permission::EncountersFinish)
}

/// Everything the consultation offers, in one call.
async fn all(a: Auth) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    tools::provision(&a.db).await?;
    ok(json!({
        "favourites": tools::favourites(&a.db, &a.user.id).await?,
        "order_sets": tools::order_sets(&a.db, false).await?,
        "forms": tools::forms(&a.db, false).await?,
    }))
}

#[derive(Deserialize)]
struct Fav {
    name: String,
    items: Vec<MedicineIn>,
}

async fn save_favourite(a: Auth, Json(f): Json<Fav>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(tools::save_favourite(&a.db, &a.user.id, &f.name, &f.items).await?)
}

async fn remove_favourite(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(tools::remove_favourite(&a.db, &a.user.id, &id).await?)
}

async fn sets(ad: Admin) -> ApiResult<Json<Value>> {
    tools::provision(&ad.a.db).await?;
    ok(tools::order_sets(&ad.a.db, true).await?)
}

async fn add_set(ad: Admin, Json(s): Json<OrderSet>) -> ApiResult<Json<Value>> {
    ok(tools::save_order_set(&ad.a.db, None, &s).await?)
}

async fn save_set(ad: Admin, Path(id): Path<String>, Json(s): Json<OrderSet>) -> ApiResult<Json<Value>> {
    ok(tools::save_order_set(&ad.a.db, Some(&id), &s).await?)
}

async fn forms(ad: Admin) -> ApiResult<Json<Value>> {
    tools::provision(&ad.a.db).await?;
    ok(tools::forms(&ad.a.db, true).await?)
}

async fn add_form(ad: Admin, Json(f): Json<Form>) -> ApiResult<Json<Value>> {
    ok(tools::save_form(&ad.a.db, None, &f).await?)
}

async fn save_form(ad: Admin, Path(id): Path<String>, Json(f): Json<Form>) -> ApiResult<Json<Value>> {
    ok(tools::save_form(&ad.a.db, Some(&id), &f).await?)
}
