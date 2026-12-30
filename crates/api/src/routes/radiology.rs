//! Radiology (mock-up docs/mockups/radiology.html, port step 6b).

use super::patients::{MAX_FILE, document_link, keep_document};
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::patient_record::DocumentInfo;
use clinicflow_store::repo::{catalog as lists, encounters, lab, patient_care, radiology as rad};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/radiology/catalog", get(catalog))
        .route("/radiology/rooms", get(rooms))
        .route("/radiology/scans", get(scans).post(scan_add))
        .route("/radiology/scans/{id}", post(scan_save))
        .route("/radiology/room-list", get(room_list).post(room_add))
        .route("/radiology/room-list/{id}", post(room_save))
        .route("/radiology/room-list/{id}/remove", post(room_remove))
        .route("/radiology/worklist", get(worklist))
        .route("/radiology/day", get(day))
        .route("/radiology/slots", get(slots))
        .route("/radiology/referring-doctors", get(referring))
        .route("/radiology/orders", post(register))
        .route("/radiology/exams/{id}", get(exam))
        .route("/radiology/exams/{id}/images", post(add_image).layer(DefaultBodyLimit::max(MAX_FILE + 1024)))
        .route("/radiology/images/{id}/remove", post(remove_image))
        .route("/radiology/images/{id}/link", post(image_link))
        .route("/radiology/exams/{id}/book", post(book))
        .route("/radiology/exams/{id}/cancel", post(cancel))
        .route("/radiology/exams/{id}/start", post(start))
        .route("/radiology/exams/{id}/done", post(done))
        .route("/radiology/exams/{id}/report", post(save_report))
        .route("/radiology/exams/{id}/sign", post(sign))
        .route("/radiology/exams/{id}/amend", post(amend))
        .route("/radiology/reports/{id}", get(report))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn need(a: &Auth, p: Permission) -> Result<(), ApiError> {
    a.module("radiology")?;
    a.require(p)
}

fn staff(a: &Auth) -> bool {
    a.can(Permission::ScanDesk) || a.can(Permission::ScanPerform) || a.can(Permission::ScanReport)
}

/// The scan department, or a doctor reading reports.
fn reader(a: &Auth) -> Result<(), ApiError> {
    a.module("radiology")?;
    if staff(a) || a.can(Permission::EncountersFinish) || a.can(Permission::ClinicalDocuments) {
        Ok(())
    } else {
        Err(ApiError::forbidden("You cannot see scans"))
    }
}

async fn catalog(a: Auth) -> ApiResult<Json<Value>> {
    reader(&a)?;
    ok(rad::catalog(&a.db).await?)
}

async fn rooms(a: Auth) -> ApiResult<Json<Value>> {
    reader(&a)?;
    let mine = a.user.clinic_id.clone();
    let rooms: Vec<rad::Room> = rad::rooms(&a.db).await?.into_iter().filter(|r| mine.as_deref().is_none_or(|c| c == r.clinic_id)).collect();
    ok(rooms)
}

pub(super) fn keeper(a: &Auth) -> Result<(), ApiError> {
    need(a, Permission::ScanCatalog)
}

/// The list as its editor sees it.
async fn scans(a: Auth) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(lists::scans(&a.db).await?)
}

async fn scan_add(a: Auth, Json(s): Json<lists::ScanInput>) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(json!({"id": lists::save_scan(&a.db, None, &s).await?}))
}

async fn scan_save(a: Auth, Path(id): Path<String>, Json(s): Json<lists::ScanInput>) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    ok(json!({"id": lists::save_scan(&a.db, Some(&id), &s).await?}))
}

/// Rooms belong to a clinic: staff of one clinic change only their own.
fn own_room(a: &Auth, clinic: &str) -> Result<(), ApiError> {
    keeper(a)?;
    match a.user.clinic_id.as_deref() {
        Some(c) if c != clinic => Err(ApiError::forbidden("You can only change your own clinic's rooms")),
        _ => Ok(()),
    }
}

async fn room_list(a: Auth) -> ApiResult<Json<Value>> {
    keeper(&a)?;
    let mine = a.user.clinic_id.clone();
    let keep = |c: &str| mine.as_deref().is_none_or(|m| m == c);
    let rooms: Vec<rad::Room> = rad::rooms(&a.db).await?.into_iter().filter(|r| keep(&r.clinic_id)).collect();
    let clinics: Vec<Value> = lists::clinics(&a.db).await?.into_iter().filter(|c| keep(&c.0)).map(|(id, name)| json!({"id": id, "name": name})).collect();
    ok(json!({"rooms": rooms, "clinics": clinics}))
}

async fn room_add(a: Auth, Json(r): Json<lists::RoomInput>) -> ApiResult<Json<Value>> {
    own_room(&a, &r.clinic_id)?;
    ok(json!({"id": lists::save_room(&a.db, None, &r).await?}))
}

async fn room_save(a: Auth, Path(id): Path<String>, Json(r): Json<lists::RoomInput>) -> ApiResult<Json<Value>> {
    own_room(&a, &lists::room_clinic(&a.db, &id).await?)?;
    ok(json!({"id": lists::save_room(&a.db, Some(&id), &r).await?}))
}

async fn room_remove(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    own_room(&a, &lists::room_clinic(&a.db, &id).await?)?;
    lists::remove_room(&a.db, &id).await?;
    ok(json!({}))
}

#[derive(Deserialize)]
struct Wl {
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    search: Option<String>,
}

async fn worklist(a: Auth, Query(q): Query<Wl>) -> ApiResult<Json<Value>> {
    a.module("radiology")?;
    if !staff(&a) {
        return Err(ApiError::forbidden("You cannot see the scan work queue"));
    }
    let stage = q.stage.as_deref().unwrap_or("book");
    let (counts, cards) = rad::worklist(&a.db, stage, q.search.as_deref()).await?;
    let stages: Vec<Value> =
        rad::STAGES.iter().map(|(k, label)| json!({"key": k, "label": label, "count": counts.iter().find(|c| c.0 == *k).map(|c| c.1).unwrap_or(0)})).collect();
    Ok(Json(json!({"data": cards, "stages": stages})))
}

#[derive(Deserialize)]
struct DayQ {
    date: String,
}

/// A day by room, for the scan department at its own clinic.
async fn day(a: Auth, Query(q): Query<DayQ>) -> ApiResult<Json<Value>> {
    a.module("radiology")?;
    if !staff(&a) {
        return Err(ApiError::forbidden("You cannot see the scan work queue"));
    }
    let mine = a.user.clinic_id.clone();
    let rooms: Vec<rad::RoomDay> = rad::day_by_room(&a.db, &q.date).await?.into_iter().filter(|r| mine.as_deref().is_none_or(|c| c == r.clinic_id)).collect();
    ok(rooms)
}

#[derive(Deserialize)]
struct SlotQ {
    room_id: String,
    date: String,
    minutes: i64,
    #[serde(default)]
    except: Option<String>,
}

async fn slots(a: Auth, Query(q): Query<SlotQ>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanDesk)?;
    ok(rad::slots(&a.db, &q.room_id, &q.date, q.minutes, q.except.as_deref()).await?)
}

async fn referring(a: Auth) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanDesk)?;
    ok(lab::referring_doctors(&a.db).await?)
}

async fn register(State(s): State<AppState>, a: Auth, Json(n): Json<rad::NewScanOrder>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanDesk)?;
    if n.payment.is_some() {
        a.require(Permission::PaymentsCollect)?;
    }
    let clinic = match a.user.clinic_id.clone() {
        Some(c) => c,
        None => encounters::clinic_ids(&a.db).await?.into_iter().next().ok_or_else(|| ApiError::invalid("Add a clinic first"))?,
    };
    let mut tx = a.db.begin().await?;
    let out = rad::register(&mut tx, &n, &a.user.id, &clinic, a.can(Permission::InvoicesDiscountAny), s.max_discount_pct).await?;
    tx.commit().await?;
    ok(out)
}

async fn exam(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    ok(rad::exam(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct Book {
    room_id: String,
    starts_at: i64,
}

async fn book(a: Auth, Path(id): Path<String>, Json(b): Json<Book>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanDesk)?;
    ok(rad::book(&a.db, &id, &b.room_id, b.starts_at).await?)
}

#[derive(Deserialize)]
struct Reason {
    reason: String,
}

async fn cancel(a: Auth, Path(id): Path<String>, Json(r): Json<Reason>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanDesk)?;
    ok(rad::cancel(&a.db, &id, &r.reason).await?)
}

async fn start(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanPerform)?;
    ok(rad::start(&a.db, &id, &a.user.id).await?)
}

#[derive(Deserialize, Default)]
struct Done {
    #[serde(default)]
    notes: Option<String>,
}

async fn done(a: Auth, Path(id): Path<String>, Json(d): Json<Done>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanPerform)?;
    ok(rad::done(&a.db, &id, d.notes.as_deref(), &a.user.id).await?)
}

async fn save_report(a: Auth, Path(id): Path<String>, Json(r): Json<rad::ReportIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanReport)?;
    ok(rad::save_report(&a.db, &id, &r).await?)
}

async fn sign(a: Auth, Path(id): Path<String>, Json(r): Json<rad::ReportIn>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanReport)?;
    ok(rad::sign(&a.db, &id, &r, &a.user.id).await?)
}

#[derive(Deserialize)]
struct Amend {
    #[serde(flatten)]
    report: rad::ReportIn,
    reason: String,
}

async fn amend(a: Auth, Path(id): Path<String>, Json(m): Json<Amend>) -> ApiResult<Json<Value>> {
    need(&a, Permission::ScanReport)?;
    ok(rad::amend(&a.db, &id, &m.report, &m.reason, &a.user.id).await?)
}

/// A signed version as it was frozen.
async fn report(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    ok(rad::printed(&a.db, &id).await?)
}

// ---------------------------------------------------------------- images

fn images(a: &Auth) -> Result<(), ApiError> {
    a.module("radiology")?;
    if a.can(Permission::ScanPerform) || a.can(Permission::ScanReport) { Ok(()) } else { Err(ApiError::forbidden("Only the scan staff add images")) }
}

#[derive(Deserialize)]
struct FileName {
    #[serde(default)]
    name: String,
}

/// The file is the request body, as for a patient's document. A DICOM file is known by its mark, since browsers do
/// not name its type.
async fn add_image(
    State(s): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
    Query(f): Query<FileName>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    images(&a)?;
    let said = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_lowercase();
    let (mime, ext) = match said.as_str() {
        _ if body.get(128..132) == Some(b"DICM") => ("application/dicom", "dcm"),
        "image/jpeg" => ("image/jpeg", "jpg"),
        "image/png" => ("image/png", "png"),
        "image/webp" => ("image/webp", "webp"),
        "application/pdf" => ("application/pdf", "pdf"),
        _ => return Err(ApiError::invalid("JPG, PNG, WebP, PDF or DICOM files only")),
    };
    let (patient, scan) = rad::images_open(&a.db, &id).await?;
    let stem = f.name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&f.name).trim();
    let title: String = if stem.is_empty() { scan } else { format!("{scan}, {stem}") }.chars().take(160).collect();
    let info = DocumentInfo { category: "scan_image".into(), title, document_date: Some(clinicflow_store::today()) };
    let d = keep_document(&s, &a, &patient, &info, &f.name, mime, ext, &body).await?;
    ok(rad::add_image(&a.db, &id, &d.id).await?)
}

async fn remove_image(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    images(&a)?;
    ok(rad::remove_image(&a.db, &id).await?)
}

async fn image_link(State(s): State<AppState>, a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    reader(&a)?;
    let (patient, doc) = rad::image_document(&a.db, &id).await?;
    let may = staff(&a) || patient_care::care(&a.db, &a.user, &patient).await?.open;
    document_link(&s, &a, &patient, &doc, may && a.can(Permission::ClinicalDocuments)).await
}
