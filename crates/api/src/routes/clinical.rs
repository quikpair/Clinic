//! Nurse vitals and the doctor's consultation (mock-up docs/mockups/vitals-consultation.html, port step 5).

use crate::error::ApiResult;
use crate::{ApiError, Auth};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::clinical::{self as cl, AllergyIn, Complete, ConditionIn, NoteIn, VitalsIn};
use clinicflow_store::repo::letters::{self, CertificateIn, Kind, ReferralIn};
use clinicflow_store::repo::{doctors, encounters, patient_record, prescription};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/vitals/today", get(worklist))
        .route("/encounters/{id}/vitals", get(vitals_of).post(record_vitals))
        .route("/consultations/mine", get(mine))
        .route("/consultations/{id}", get(consultation))
        .route("/consultations/{id}/draft", post(save_draft))
        .route("/consultations/{id}/diagnoses", post(add_diagnosis))
        .route("/consultations/{id}/complete", post(complete))
        .route("/consultations/{id}/versions", get(versions))
        .route("/consultations/{id}/prescription", post(prescription_pdf))
        .route("/consultations/{id}/prescription/send", post(prescription_send))
        .route("/consultations/colleagues", get(colleagues))
        .route("/consultations/{id}/certificates", post(certificate))
        .route("/consultations/{id}/referrals", post(refer))
        .route("/certificates/{id}/cancel", post(cancel_certificate))
        .route("/referrals/{id}/cancel", post(cancel_referral))
        .route("/conditions/{id}/remove", post(remove_condition))
        .route("/clinical-notes/{id}/amend", post(amend))
        .route("/patients/{id}/allergies", get(allergies).post(add_allergy))
        .route("/patients/{id}/no-known-allergies", post(no_known_allergies))
        .route("/allergies/{id}/remove", post(remove_allergy))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

/// Reading clinical records: doctors, nurses, lab and scan staff, admins.
fn read(a: &Auth) -> Result<(), ApiError> {
    a.module("reception")?;
    if a.can(Permission::ClinicalDocuments) || a.can(Permission::EncountersFinish) {
        Ok(())
    } else {
        Err(ApiError::forbidden("You cannot see clinical records"))
    }
}

fn doctor(a: &Auth) -> Result<(), ApiError> {
    a.module("reception")?;
    a.require(Permission::EncountersFinish)
}

async fn worklist(a: Auth) -> ApiResult<Json<Value>> {
    a.module("reception")?;
    a.require(Permission::VitalsRecord)?;
    ok(cl::vitals_worklist(&a.db).await?)
}

async fn vitals_of(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    read(&a)?;
    ok(cl::vitals_of(&a.db, &id).await?)
}

async fn record_vitals(a: Auth, Path(id): Path<String>, Json(v): Json<VitalsIn>) -> ApiResult<Json<Value>> {
    a.module("reception")?;
    a.require(Permission::VitalsRecord)?;
    ok(cl::record_vitals(&a.db, &id, &v, Some(&a.user.id)).await?)
}

/// The signed-in doctor's patients today (with their status), for the Consult page.
async fn mine(a: Auth) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    let d = doctors::doctor_of_user(&a.db, &a.user.id).await?.ok_or_else(|| ApiError::invalid("Your login is not linked to a doctor"))?;
    ok(encounters::today_list(&a.db, Some(&d.id)).await?)
}

async fn consultation(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    read(&a)?;
    ok(cl::consultation(&a.db, &id).await?)
}

/// A link to the prescription as a PDF, good for five minutes.
async fn prescription_pdf(State(s): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    read(&a)?;
    let p = prescription::pdf(&a.db, &id).await?;
    patient_record::log_access(&a.db, &p.patient_id, Some(&a.user.id), "document", Some("Opened the prescription")).await?;
    super::patients::paper_link(&s, &a.tenant.slug, p.name, p.bytes)
}

async fn prescription_send(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    read(&a)?;
    a.module("whatsapp")?;
    prescription::send(&a.db, &id, &a.user.id).await?;
    ok(true)
}

async fn save_draft(a: Auth, Path(id): Path<String>, Json(n): Json<NoteIn>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(cl::save_draft(&a.db, &id, &n, Some(&a.user.id)).await?)
}

async fn add_diagnosis(a: Auth, Path(id): Path<String>, Json(c): Json<ConditionIn>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(cl::add_diagnosis(&a.db, &id, &c, Some(&a.user.id)).await?)
}

async fn remove_condition(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    cl::remove_condition(&a.db, &id).await?;
    ok(json!({"removed": true}))
}

async fn complete(a: Auth, Path(id): Path<String>, Json(c): Json<Complete>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(cl::complete(&a.db, &id, &c, Some(&a.user.id)).await?)
}

/// Doctors a patient can be referred to.
async fn colleagues(a: Auth) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(letters::colleagues(&a.db, &a.user.id).await?)
}

/// Note the letter in the record's "Who opened" list, and answer with everything written for the patient.
async fn written(a: &Auth, encounter: &str, id: String, what: &str) -> ApiResult<Json<Value>> {
    let e = encounters::get(&a.db, encounter).await?;
    patient_record::log_access(&a.db, &e.patient_id, Some(&a.user.id), "change", Some(what)).await?;
    ok(json!({"id": id, "letters": letters::of_patient(&a.db, &e.patient_id).await?}))
}

async fn certificate(a: Auth, Path(id): Path<String>, Json(c): Json<CertificateIn>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    let made = letters::certificate(&a.db, &id, &c, &a.user.id).await?;
    written(&a, &id, made, "Medical certificate").await
}

async fn refer(a: Auth, Path(id): Path<String>, Json(r): Json<ReferralIn>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    let made = letters::refer(&a.db, &id, &r, &a.user.id).await?;
    written(&a, &id, made, "Referral").await
}

#[derive(Deserialize)]
struct Why {
    reason: String,
}

async fn cancel_certificate(a: Auth, Path(id): Path<String>, Json(w): Json<Why>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    letters::cancel(&a.db, Kind::Certificate, &id, &w.reason, &a.user.id).await?;
    ok(json!({"cancelled": true}))
}

async fn cancel_referral(a: Auth, Path(id): Path<String>, Json(w): Json<Why>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    letters::cancel(&a.db, Kind::Referral, &id, &w.reason, &a.user.id).await?;
    ok(json!({"cancelled": true}))
}

async fn versions(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    read(&a)?;
    ok(cl::note_versions(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct Amend {
    #[serde(flatten)]
    note: NoteIn,
    reason: String,
}

async fn amend(a: Auth, Path(id): Path<String>, Json(m): Json<Amend>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    ok(cl::amend(&a.db, &id, &m.note, &m.reason, Some(&a.user.id)).await?)
}

async fn allergies(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    read(&a)?;
    ok(cl::allergies_of(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct NewAllergy {
    #[serde(flatten)]
    allergy: AllergyIn,
    #[serde(default)]
    encounter_id: Option<String>,
}

/// Doctors and nurses record allergies.
async fn add_allergy(a: Auth, Path(id): Path<String>, Json(n): Json<NewAllergy>) -> ApiResult<Json<Value>> {
    a.module("reception")?;
    if !(a.can(Permission::EncountersFinish) || a.can(Permission::VitalsRecord)) {
        return Err(ApiError::forbidden("You cannot record allergies"));
    }
    ok(cl::add_allergy(&a.db, &id, n.encounter_id.as_deref(), &n.allergy, Some(&a.user.id)).await?)
}

async fn remove_allergy(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    doctor(&a)?;
    cl::remove_allergy(&a.db, &id).await?;
    ok(json!({"removed": true}))
}

#[derive(Deserialize)]
struct Nka {
    on: bool,
}

async fn no_known_allergies(a: Auth, Path(id): Path<String>, Json(n): Json<Nka>) -> ApiResult<Json<Value>> {
    a.module("reception")?;
    if !(a.can(Permission::EncountersFinish) || a.can(Permission::VitalsRecord)) {
        return Err(ApiError::forbidden("You cannot record allergies"));
    }
    cl::set_no_known_allergies(&a.db, &id, n.on).await?;
    ok(json!({"no_known_allergies": n.on}))
}
