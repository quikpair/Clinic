//! Settings › Booking steps (mock-up docs/mockups/booking-steps.html): what patients are asked when they book.

use super::admin::Admin;
use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::booking_steps::{Steps, find};
use clinicflow_store::repo::{booking_steps as steps, whatsapp as wa};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/booking-steps", get(one).post(save))
        .route("/admin/booking-steps/remove", post(remove))
        .route("/admin/booking-steps/forms", post(try_again))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// Empty: the company's steps, for its own administrators. Else one clinic's.
fn clinic(ad: &Admin, c: &Option<String>) -> Result<Option<String>, ApiError> {
    ad.a.module("booking")?;
    let c = c.clone().filter(|c| !c.is_empty());
    let may = ad.scope.company_admin || c.as_ref().is_some_and(|c| ad.scope.clinics.contains(c));
    if may { Ok(c) } else { Err(ApiError::forbidden("Choose one of your clinics")) }
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    clinic: Option<String>,
}

async fn state(s: &AppState, ad: &Admin, c: Option<&str>) -> ApiResult<Json<Value>> {
    let db = &ad.a.db;
    let form = steps::form(db, c).await?;
    let mut numbers = vec![];
    if ad.a.tenant.has_module("whatsapp")
        && let Some(v) = &form.live.version_id
    {
        let used = steps::clinics_of(db, v).await?;
        for n in wa::numbers(db).await?.into_iter().filter(|n| n.is_active != 0 && n.clinic_id.as_ref().is_none_or(|k| used.contains(k))) {
            let f = steps::flow(db, &n.id, v).await?;
            numbers.push(json!({"number": n.display_phone_number, "status": f.as_ref().map(|f| f.status.clone()), "error": f.and_then(|f| f.last_error)}));
        }
    }
    let clinics: Vec<Value> = steps::clinics(db)
        .await?
        .into_iter()
        .filter(|k| ad.scope.company_admin || ad.scope.clinics.contains(&k.id))
        .map(|k| json!({"id": k.id, "name": k.name}))
        .collect();
    ok(json!({
        "form": form, "clinics": clinics, "company": ad.scope.company_admin, "numbers": numbers, "can_pay": s.payments.ready(&ad.a.tenant, db).await?,
    }))
}

async fn one(State(s): State<AppState>, ad: Admin, Query(q): Query<Which>) -> ApiResult<Json<Value>> {
    // A clinic administrator starts at their own clinic.
    let first = q.clinic.filter(|c| !c.is_empty()).or_else(|| if ad.scope.company_admin { None } else { ad.scope.clinics.first().cloned() });
    let c = clinic(&ad, &first)?;
    state(&s, &ad, c.as_deref()).await
}

#[derive(Deserialize)]
struct Save {
    #[serde(default)]
    clinic: Option<String>,
    steps: Steps,
    #[serde(default)]
    publish: bool,
}

async fn save(State(s): State<AppState>, ad: Admin, Json(b): Json<Save>) -> ApiResult<Json<Value>> {
    let c = clinic(&ad, &b.clinic)?;
    if b.publish && find(&b.steps.blocks, "payment").is_some() && !s.payments.ready(&ad.a.tenant, &ad.a.db).await? {
        return Err(ApiError::invalid("Set up Settings, Online payment first, or take the Payment step out"));
    }
    if let Some(v) = steps::save(&ad.a.db, c.as_deref(), &b.steps, b.publish, &ad.a.user.id).await? {
        s.whatsapp.want_forms(&ad.a.tenant, &ad.a.db, &v, false).await?;
    }
    state(&s, &ad, c.as_deref()).await
}

async fn remove(State(s): State<AppState>, ad: Admin, Json(b): Json<Which>) -> ApiResult<Json<Value>> {
    let c = clinic(&ad, &b.clinic)?;
    steps::remove(&ad.a.db, c.as_deref()).await?;
    state(&s, &ad, c.as_deref()).await
}

/// WhatsApp refused the form: send it again.
async fn try_again(State(s): State<AppState>, ad: Admin, Json(b): Json<Which>) -> ApiResult<Json<Value>> {
    let c = clinic(&ad, &b.clinic)?;
    if let Some(v) = steps::live(&ad.a.db, c.as_deref()).await?.version_id {
        s.whatsapp.want_forms(&ad.a.tenant, &ad.a.db, &v, true).await?;
    }
    state(&s, &ad, c.as_deref()).await
}
