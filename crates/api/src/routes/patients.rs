//! Patients (mock-up docs/mockups/patients-doctors.html): phone-first search, "Already registered?", the record
//! (details, visits, family, documents, bills, who opened), merge, archive. Documents are stored on this server and
//! opened through short-lived private links; every opening is logged.

use crate::error::ApiResult;
use crate::storage::LOCAL;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::patient_care as care;
use clinicflow_store::repo::patient_record::{self as rec, DocumentInfo, MatchQuery, MergeRequest, NewContact, NewRelation, StoredFile};
use clinicflow_store::repo::patients::{self, NewPatient};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Largest document: 20 MB (today's limit).
pub(super) const MAX_FILE: usize = 20 * 1024 * 1024;
/// How long an opening link works.
const LINK_SECONDS: i64 = 300;

#[derive(Clone, Debug)]
pub struct FileLink {
    pub tenant: String,
    pub disk: String,
    pub path: String,
    pub mime: String,
    pub name: String,
    /// A paper made for this link; nothing on disk.
    pub bytes: Option<Vec<u8>>,
    pub expires_at: i64,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/patients", get(search).post(create))
        .route("/patients/matches", post(matches))
        .route("/patients/options", get(options))
        .route("/patients/{id}/record", get(record).post(update))
        .route("/patients/{id}/visits", get(visits))
        .route("/patients/{id}/bills", get(bills))
        .route("/patients/{id}/statement", get(statement))
        .route("/patients/{id}/access", get(access))
        .route("/patients/{id}/open", post(open_closed))
        .route("/patients/{id}/consents", get(consents).post(decide))
        .route("/patients/{id}/archive", post(archive))
        .route("/patients/{id}/not-duplicate", post(not_duplicate))
        .route("/patients/{id}/contacts", post(add_contact))
        .route("/patients/{id}/contacts/{cid}/remove", post(remove_contact))
        .route("/patients/{id}/family-name", post(family_name))
        .route("/patients/{id}/family", post(add_family))
        .route("/patients/{id}/family/{rid}/remove", post(remove_family))
        .route("/patients/{id}/documents", get(documents).post(upload).layer(DefaultBodyLimit::max(MAX_FILE + 1024)))
        .route("/patients/{id}/documents/{did}/link", post(link))
        .route("/patients/{id}/documents/{did}/portal", post(show_in_portal))
        .route("/patients/{id}/merge-preview", get(merge_preview))
        .route("/patients/merge", post(merge))
        .route("/files/{token}", get(open_file))
}

fn ok<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    q: String,
    #[serde(default)]
    phone: String,
}

/// `?phone=` everyone on that number; `?q=` name, MRN, old file no. or part of a phone; neither: recently registered.
async fn search(a: Auth, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let list = if !q.phone.trim().is_empty() {
        patients::by_phone(&a.db, &q.phone).await?
    } else {
        let mut list = patients::search(&a.db, &q.q, 30).await?;
        // A merged MRN finds the record it was merged into.
        if list.is_empty()
            && let Some(id) = rec::by_number(&a.db, &q.q).await?
            && let Ok(r) = rec::record(&a.db, &id).await
        {
            list.push(patients::get(&a.db, &r.patient.id).await?);
        }
        list
    };
    ok(rec::cards(&a.db, list).await?)
}

async fn create(a: Auth, Json(p): Json<NewPatient>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    let mut tx = a.db.begin().await?;
    let p = patients::create(&mut tx, &p, a.user.clinic_id.as_deref(), Some(&a.user.id)).await?;
    tx.commit().await?;
    rec::log_access(&a.db, &p.id, Some(&a.user.id), "change", Some("Registered")).await?;
    ok(p)
}

async fn matches(a: Auth, Json(q): Json<MatchQuery>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    ok(rec::matches(&a.db, &q).await?)
}

/// Lists the screens offer: relationships, document types, languages.
async fn options(a: Auth) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    ok(json!({
        "relationships": rec::RELATIONSHIPS.iter().map(|(k, l)| json!({"key": k, "label": l})).collect::<Vec<_>>(),
        "categories": rec::CATEGORIES.iter().map(|(k, l, c)| json!({"key": k, "label": l, "clinical": c})).collect::<Vec<_>>(),
        "can_edit": a.can(Permission::PatientsEdit),
        "can_merge": a.can(Permission::PatientsMerge),
        "clinical": a.can(Permission::ClinicalDocuments),
        "is_admin": a.is_admin(),
    }))
}

#[derive(Deserialize)]
struct Opening {
    /// Set when staff open the record (not when the screen refreshes after a change), so "Who opened" counts it once.
    #[serde(default)]
    open: bool,
}

async fn record(a: Auth, Path(id): Path<String>, Query(o): Query<Opening>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let r = rec::record(&a.db, &id).await?;
    if o.open {
        rec::log_access(&a.db, &r.patient.id, Some(&a.user.id), "open", None).await?;
    }
    let mut v = json!(r);
    let c = care::care(&a.db, &a.user, &r.patient.id).await?;
    v["care"] = json!({"open": c.open, "until": c.until, "can_open": may_open(&a)});
    ok(v)
}

/// Doctors and nurses open another clinic's record with a reason.
fn may_open(a: &Auth) -> bool {
    a.can(Permission::VitalsRecord) && a.can(Permission::ClinicalDocuments)
}

#[derive(Deserialize)]
struct Why {
    reason: String,
}

async fn open_closed(a: Auth, Path(id): Path<String>, Json(w): Json<Why>) -> ApiResult<Json<Value>> {
    if !may_open(&a) {
        return Err(ApiError::forbidden("Only doctors and nurses open another clinic's record"));
    }
    ok(care::open_with_reason(&a.db, &a.user, &id, &w.reason).await?)
}

async fn consents(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    ok(care::consents(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct Decision {
    kind: String,
    granted: bool,
    #[serde(default)]
    note: Option<String>,
}

async fn decide(a: Auth, Path(id): Path<String>, Json(d): Json<Decision>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    ok(care::decide(&a.db, &id, &d.kind, d.granted, d.note.as_deref(), Some(&a.user.id)).await?)
}

async fn update(a: Auth, Path(id): Path<String>, Json(p): Json<NewPatient>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    ok(rec::update(&a.db, &id, &p, Some(&a.user.id)).await?)
}

async fn visits(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    ok(rec::visits(&a.db, &id).await?)
}

async fn bills(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    ok(rec::bills(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct Dates {
    from: String,
    to: String,
}

/// Bills and payments of a period, on the clinic's paper. Printing it shows in "Who opened".
async fn statement(a: Auth, Path(id): Path<String>, Query(d): Query<Dates>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let clinic = super::cash::clinic_of(&a).await?;
    let s = rec::statement(&a.db, &id, &d.from, &d.to, &clinic).await?;
    rec::log_access(&a.db, &id, Some(&a.user.id), "document", Some("Statement of account")).await?;
    ok(s)
}

/// "Who opened": admins only, as in patient.html.
async fn access(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !a.is_admin() {
        return Err(ApiError::forbidden("Only an admin can see who opened a record"));
    }
    ok(rec::access_log(&a.db, &id).await?)
}

#[derive(Deserialize)]
struct Archive {
    archived: bool,
}

async fn archive(a: Auth, Path(id): Path<String>, Json(b): Json<Archive>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    rec::set_archived(&a.db, &id, b.archived, Some(&a.user.id)).await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Named {
    #[serde(default)]
    name: String,
}

async fn family_name(a: Auth, Path(id): Path<String>, Json(b): Json<Named>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    rec::name_phone(&a.db, &id, &b.name, Some(&a.user.id)).await?;
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Other {
    other_id: String,
}

async fn not_duplicate(a: Auth, Path(id): Path<String>, Json(b): Json<Other>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    rec::not_duplicate(&a.db, &id, &b.other_id, Some(&a.user.id)).await?;
    ok(json!({"ok": true}))
}

async fn add_contact(a: Auth, Path(id): Path<String>, Json(c): Json<NewContact>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    ok(rec::add_contact(&a.db, &id, &c, Some(&a.user.id)).await?)
}

async fn remove_contact(a: Auth, Path((id, cid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    rec::remove_contact(&a.db, &id, &cid, Some(&a.user.id)).await?;
    ok(json!({"ok": true}))
}

async fn add_family(a: Auth, Path(id): Path<String>, Json(r): Json<NewRelation>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    rec::add_relation(&a.db, &id, &r, Some(&a.user.id)).await?;
    ok(rec::record(&a.db, &id).await?.family)
}

async fn remove_family(a: Auth, Path((id, rid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    rec::remove_relation(&a.db, &id, &rid, Some(&a.user.id)).await?;
    ok(rec::record(&a.db, &id).await?.family)
}

async fn documents(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let clinical = a.can(Permission::ClinicalDocuments) && care::care(&a.db, &a.user, &id).await?.open;
    let here = a.db.device_id().to_owned();
    let list: Vec<Value> = rec::documents(&a.db, &id, clinical)
        .await?
        .into_iter()
        .map(|d| {
            let mut v = json!(d);
            v["here"] = json!(d.node == here);
            v
        })
        .collect();
    ok(json!({"documents": list, "hidden_clinical": !clinical}))
}

#[derive(Deserialize)]
struct Upload {
    category: String,
    title: String,
    #[serde(default)]
    document_date: Option<String>,
    #[serde(default)]
    name: String,
}

pub(crate) const MIMES: [(&str, &str); 5] =
    [("application/pdf", "pdf"), ("image/jpeg", "jpg"), ("image/png", "png"), ("image/webp", "webp"), ("image/heic", "heic")];

/// The file is the request body; its type is the Content-Type header; the rest comes in the query.
async fn upload(
    State(s): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
    Query(u): Query<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsEdit)?;
    let info = DocumentInfo { category: u.category, title: u.title, document_date: u.document_date };
    rec::check_document(&info)?;
    let mime = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_lowercase();
    let Some((_, ext)) = MIMES.iter().find(|(m, _)| *m == mime) else {
        return Err(ApiError::invalid("PDF or image only (JPG, PNG, WebP, HEIC)"));
    };
    ok(keep_document(&s, &a, &id, &info, &u.name, &mime, ext, &body).await?)
}

/// Save a file in the company's storage and add it to the patient's documents.
#[allow(clippy::too_many_arguments)]
pub(super) async fn keep_document(
    s: &AppState,
    a: &Auth,
    patient: &str,
    info: &DocumentInfo,
    name: &str,
    mime: &str,
    ext: &str,
    body: &Bytes,
) -> Result<rec::PatientDocument, ApiError> {
    if body.is_empty() {
        return Err(ApiError::invalid("Choose a file"));
    }
    if body.len() > MAX_FILE {
        return Err(ApiError::invalid("The file is larger than 20 MB"));
    }
    let doc_id = clinicflow_domain::new_id();
    let rel = format!("{}/{}.{ext}", a.tenant.slug, doc_id);
    let place =
        s.put_file(&a.tenant, &rel, body, mime).await.map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", "Could not save the file"))?;
    let name = name.trim();
    let f = StoredFile {
        id: doc_id,
        disk: place.disk.clone(),
        node: a.db.device_id().to_owned(),
        path: rel.clone(),
        original_name: if name.is_empty() { format!("document.{ext}") } else { name.chars().take(200).collect() },
        mime: mime.to_owned(),
        size: body.len() as i64,
        checksum: hex::encode(Sha256::digest(body)),
    };
    match rec::add_document(&a.db, patient, info, &f, a.user.clinic_id.as_deref(), Some(&a.user.id)).await {
        Ok(d) => Ok(d),
        Err(e) => {
            s.drop_file(&place.disk, &rel, body.len() as i64).await;
            Err(e.into())
        }
    }
}

/// A private link to open one document, good for five minutes. The opening is logged now.
async fn link(State(s): State<AppState>, a: Auth, Path((id, did)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsView)?;
    let clinical = a.can(Permission::ClinicalDocuments) && care::care(&a.db, &a.user, &id).await?.open;
    document_link(&s, &a, &id, &did, clinical).await
}

#[derive(Deserialize)]
struct Shown {
    on: bool,
}

/// The "Show in portal" switch on a document.
async fn show_in_portal(a: Auth, Path((id, did)): Path<(String, String)>, Json(b): Json<Shown>) -> ApiResult<Json<Value>> {
    a.module("patient_portal")?;
    a.require(Permission::PatientsEdit)?;
    let clinical = a.can(Permission::ClinicalDocuments) && care::care(&a.db, &a.user, &id).await?.open;
    rec::show_in_portal(&a.db, &id, &did, clinical, b.on, Some(&a.user.id)).await?;
    ok(true)
}

pub(super) async fn document_link(s: &AppState, a: &Auth, id: &str, did: &str, clinical: bool) -> ApiResult<Json<Value>> {
    let (d, path) = rec::open_document(&a.db, id, did, clinical, Some(&a.user.id)).await?;
    file_link(s, &a.tenant.slug, a.db.device_id(), d, path, "This file was uploaded on another computer and is not copied here yet").await
}

/// On a clinic PC: a file kept online is fetched the first time someone opens it, and stays here for when the
/// internet is down.
async fn from_cloud(s: &AppState, tenant: &str, document: &str, path: &str) -> bool {
    let full = s.files_dir.join(path);
    if full.exists() {
        return true;
    }
    let ask = async {
        let t = s.tenants.by_slug(tenant).await.ok()?;
        let link = crate::sync::link(&s.tenants, &s.tenants.db(&t).await.ok()?).await.ok()??;
        let bytes = link.get_file(document).await?;
        tokio::fs::create_dir_all(full.parent()?).await.ok()?;
        tokio::fs::write(&full, bytes).await.ok()
    };
    ask.await.is_some()
}

/// The link itself; `missing` is what to say when the file is not on this server.
pub(crate) async fn file_link(s: &AppState, tenant: &str, device: &str, mut d: rec::PatientDocument, path: String, missing: &str) -> ApiResult<Json<Value>> {
    let here = if d.disk == LOCAL {
        d.node == device && s.files_dir.join(&path).exists()
    } else {
        clinicflow_store::storage::get(s.tenants.control(), &d.disk).await.is_ok()
    };
    if !here {
        if !from_cloud(s, tenant, &d.document_id, &path).await {
            return Err(ApiError::new(StatusCode::CONFLICT, "elsewhere", missing));
        }
        d.disk = LOCAL.into();
    }
    let token = hex::encode(rand::random::<[u8; 24]>());
    let now = clinicflow_store::now_ms();
    let mut links = s.links.lock().map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "links", "Try again"))?;
    links.retain(|_, l| l.expires_at > now);
    links.insert(
        token.clone(),
        FileLink {
            tenant: tenant.to_owned(),
            disk: d.disk.clone(),
            path,
            mime: d.mime.clone(),
            name: d.title.clone(),
            bytes: None,
            expires_at: now + LINK_SECONDS * 1000,
        },
    );
    ok(json!({"url": format!("/api/files/{token}"), "expires_in": LINK_SECONDS}))
}

/// The same kind of link for a paper made just now (a prescription PDF), which is kept nowhere else.
pub(crate) fn paper_link(s: &AppState, tenant: &str, name: String, bytes: Vec<u8>) -> ApiResult<Json<Value>> {
    let token = hex::encode(rand::random::<[u8; 24]>());
    let now = clinicflow_store::now_ms();
    let mut links = s.links.lock().map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "links", "Try again"))?;
    links.retain(|_, l| l.expires_at > now);
    let link = FileLink {
        tenant: tenant.to_owned(),
        disk: LOCAL.into(),
        path: format!("{tenant}/"),
        mime: "application/pdf".into(),
        name,
        bytes: Some(bytes),
        expires_at: now + LINK_SECONDS * 1000,
    };
    links.insert(token.clone(), link);
    ok(json!({"url": format!("/api/files/{token}"), "expires_in": LINK_SECONDS}))
}

async fn open_file(State(s): State<AppState>, Path(token): Path<String>) -> Response {
    let link = s.links.lock().ok().and_then(|l| l.get(&token).cloned());
    let Some(l) = link.filter(|l| l.expires_at > clinicflow_store::now_ms()) else {
        return (StatusCode::NOT_FOUND, "This link has ended. Open the document again from the patient's record.").into_response();
    };
    // The path was made by this server for this company; never follow anything else.
    if !l.path.starts_with(&format!("{}/", l.tenant)) || l.path.contains("..") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let made = match l.bytes {
        Some(b) => Some(b),
        None => s.get_file(&l.disk, &l.path).await,
    };
    match made {
        Some(bytes) => {
            let safe: String = l.name.chars().filter(|c| c.is_alphanumeric() || " -_.".contains(*c)).collect();
            (
                [
                    (header::CONTENT_TYPE, l.mime),
                    (header::CONTENT_DISPOSITION, format!("inline; filename=\"{safe}\"")),
                    (header::CACHE_CONTROL, "private, no-store".into()),
                ],
                bytes,
            )
                .into_response()
        }
        None => (StatusCode::BAD_GATEWAY, "The file cannot be reached right now. Please try again in a few minutes.").into_response(),
    }
}

#[derive(Deserialize)]
struct Dup {
    duplicate_id: String,
}

async fn merge_preview(a: Auth, Path(id): Path<String>, Query(q): Query<Dup>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsMerge)?;
    ok(rec::merge_preview(&a.db, &id, &q.duplicate_id).await?)
}

async fn merge(a: Auth, Json(m): Json<MergeRequest>) -> ApiResult<Json<Value>> {
    a.require(Permission::PatientsMerge)?;
    ok(rec::merge(&a.db, &m, Some(&a.user.id)).await?)
}
