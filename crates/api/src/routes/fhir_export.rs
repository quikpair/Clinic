//! FHIR bulk export (`$export`, port step 9g): one file of lines per type, made in the background and fetched with the
//! same company's key. Files wait on this server for a day; a restart forgets them and the other system asks again.

use super::fhir::{Fhir, answer, base, caller, known};
use crate::{ApiError, AppState};
use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use clinicflow_domain::fhir::{instant, since};
use clinicflow_store::repo::fhir::{self, Org};
use clinicflow_store::{Db, StoreError, now_ms};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Mutex;

const KEEP_MS: i64 = 24 * 3_600_000;
const PREFIX: &str = "clinicflow-fhir-";

enum Stage {
    Running,
    /// (type, count)
    Done(Vec<(String, i64)>),
    Failed,
}

struct Job {
    slug: String,
    dir: PathBuf,
    /// When it was asked for: what the files are true for.
    at: i64,
    request: String,
    state: Stage,
}

static JOBS: Mutex<Option<HashMap<String, Job>>> = Mutex::new(None);

fn jobs<T>(f: impl FnOnce(&mut HashMap<String, Job>) -> T) -> T {
    let mut j = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    f(j.get_or_insert_default())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/fhir/r4/$export", get(all).post(all))
        .route("/fhir/r4/Patient/$export", get(patients).post(patients))
        .route("/fhir/r4/Patient/{id}/$export", get(patient).post(patient))
        .route("/fhir/r4/$export-status/{job}", get(status).delete(cancel))
        .route("/fhir/r4/$export-file/{job}/{kind}", get(file))
}

/// Forget ended exports, and remove what an earlier run of the server left behind.
fn tidy() {
    let old = now_ms() - KEEP_MS;
    let gone: Vec<PathBuf> = jobs(|j| j.extract_if(|_, j| j.at < old).map(|(_, j)| j.dir).collect());
    for dir in gone {
        let _ = std::fs::remove_dir_all(dir);
    }
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let ours = e.file_name().to_string_lossy().starts_with(PREFIX);
        let age = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
        if ours && age.is_some_and(|a| a.as_millis() as i64 > KEEP_MS) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

struct Asked {
    kinds: Vec<String>,
    since: Option<i64>,
}

/// An unknown setting is refused, not ignored, as in searches.
fn parse(query: &str, patients_only: bool) -> Result<Asked, ApiError> {
    let bad = |m: String| ApiError::new(StatusCode::BAD_REQUEST, "invalid", m);
    let mut a = Asked { kinds: vec![], since: None };
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "_type" => {
                for t in v.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    known(t)?;
                    if patients_only && !fhir::of_patient(t) {
                        return Err(bad(format!("{t} does not belong to a patient. Use $export for it")));
                    }
                    if !a.kinds.iter().any(|x| x == t) {
                        a.kinds.push(t.into());
                    }
                }
            }
            "_since" => a.since = Some(since(&format!("ge{v}")).ok_or_else(|| bad("Write _since like 2026-01-31T10:00:00Z".into()))?.1),
            "_outputFormat" if ["application/fhir+ndjson", "application/ndjson", "ndjson"].contains(&v.replace(' ', "+").as_str()) => {}
            other => return Err(bad(format!("$export does not know {other}"))),
        }
    }
    if a.kinds.is_empty() {
        a.kinds = fhir::TYPES.iter().filter(|t| !patients_only || fhir::of_patient(t)).map(|t| (*t).to_owned()).collect();
    }
    Ok(a)
}

async fn all(State(s): State<AppState>, RawQuery(q): RawQuery, h: HeaderMap) -> Fhir {
    kick(s, q, h, None, false).await
}

async fn patients(State(s): State<AppState>, RawQuery(q): RawQuery, h: HeaderMap) -> Fhir {
    kick(s, q, h, None, true).await
}

async fn patient(State(s): State<AppState>, Path(id): Path<String>, RawQuery(q): RawQuery, h: HeaderMap) -> Fhir {
    kick(s, q, h, Some(id), true).await
}

async fn kick(s: AppState, q: Option<String>, h: HeaderMap, one: Option<String>, patients_only: bool) -> Fhir {
    let c = caller(&s, &h).await?;
    let q = q.unwrap_or_default();
    let asked = parse(&q, patients_only)?;
    if let Some(p) = &one {
        fhir::read(&c.db, &c.org, "Patient", p, &c.who).await?;
    }
    tidy();
    let id = format!("{:032x}", rand::random::<u128>());
    let dir = std::env::temp_dir().join(format!("{PREFIX}{id}"));
    let path = match &one {
        Some(p) => format!("Patient/{p}/$export"),
        None if patients_only => "Patient/$export".into(),
        None => "$export".into(),
    };
    let request = format!("{}/{path}{}{q}", base(&h), if q.is_empty() { "" } else { "?" });
    let job = Job { slug: c.org.slug.clone(), dir: dir.clone(), at: now_ms(), request, state: Stage::Running };
    let busy = jobs(|j| {
        if j.values().any(|x| x.slug == job.slug && matches!(x.state, Stage::Running)) {
            return true;
        }
        j.insert(id.clone(), job);
        false
    });
    if busy {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "busy", "Another export of this company is being made. Try again when it is done.").into());
    }
    let job = id.clone();
    tokio::spawn(async move {
        let done = make(&c.db, &c.org, &asked, one.as_deref(), &c.who, &dir).await;
        let state = match done {
            Ok(files) => Stage::Done(files),
            Err(e) => {
                tracing::warn!(error = %e, "bulk export not made");
                Stage::Failed
            }
        };
        // Cancelled meanwhile: nothing may stay.
        if !jobs(|j| j.get_mut(&job).map(|j| j.state = state).is_some()) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    });
    Ok((StatusCode::ACCEPTED, [(header::CONTENT_LOCATION, format!("{}/$export-status/{id}", base(&h)))]).into_response())
}

async fn make(db: &Db, org: &Org, a: &Asked, one: Option<&str>, who: &str, dir: &FilePath) -> Result<Vec<(String, i64)>, StoreError> {
    let broken = |e: std::io::Error| StoreError::Remote(format!("export file: {e}"));
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir).map_err(broken)?;
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for kind in &a.kinds {
        let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join(format!("{kind}.ndjson"))).map_err(broken)?);
        let mut write = |page: &[Value]| page.iter().try_for_each(|r| writeln!(f, "{r}")).map_err(broken);
        let n = fhir::export(db, org, kind, one, a.since, &mut seen, &mut write).await?;
        f.flush().map_err(broken)?;
        if n > 0 {
            out.push((kind.clone(), n));
        }
    }
    // Before the files can be taken.
    fhir::log_export(db, &seen, who).await?;
    Ok(out)
}

fn missing() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "This export has ended or was never made. Ask for a new one.")
}

async fn status(State(s): State<AppState>, Path(id): Path<String>, h: HeaderMap) -> Fhir {
    let c = caller(&s, &h).await?;
    let base = base(&h);
    let found = jobs(|j| {
        j.get(&id).filter(|j| j.slug == c.org.slug).map(|j| match &j.state {
            Stage::Running => None,
            Stage::Failed => Some(Err(())),
            Stage::Done(files) => {
                let output: Vec<Value> = files.iter().map(|(k, n)| json!({"type": k, "url": format!("{base}/$export-file/{id}/{k}"), "count": n})).collect();
                Some(Ok(json!({"transactionTime": instant(j.at), "request": j.request, "requiresAccessToken": true, "output": output, "error": []})))
            }
        })
    });
    match found.ok_or_else(missing)? {
        None => Ok((StatusCode::ACCEPTED, [("x-progress", "being made"), ("retry-after", "5")]).into_response()),
        Some(Ok(v)) => Ok(([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], v.to_string()).into_response()),
        Some(Err(())) => Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "export", "The export could not be made. Ask for a new one.").into()),
    }
}

async fn cancel(State(s): State<AppState>, Path(id): Path<String>, h: HeaderMap) -> Fhir {
    let c = caller(&s, &h).await?;
    let job = jobs(|j| if j.get(&id).is_some_and(|j| j.slug == c.org.slug) { j.remove(&id) } else { None }).ok_or_else(missing)?;
    let _ = std::fs::remove_dir_all(job.dir);
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn file(State(s): State<AppState>, Path((id, kind)): Path<(String, String)>, h: HeaderMap) -> Fhir {
    let c = caller(&s, &h).await?;
    known(&kind)?;
    let dir = jobs(|j| j.get(&id).filter(|j| j.slug == c.org.slug && matches!(j.state, Stage::Done(_))).map(|j| j.dir.clone())).ok_or_else(missing)?;
    let f = tokio::fs::File::open(dir.join(format!("{kind}.ndjson"))).await.map_err(|_| missing())?;
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f));
    Ok(([(header::CONTENT_TYPE, "application/fhir+ndjson"), (header::CACHE_CONTROL, "no-store")], body).into_response())
}

/// The file of a DocumentReference (`Binary/{id}`), as it is.
pub(super) async fn binary(s: &AppState, h: &HeaderMap, id: &str) -> Fhir {
    let c = caller(s, h).await?;
    let (disk, node, path, mime) = fhir::file(&c.db, id, &c.who).await?;
    // The path was made by this server for this company; never follow anything else.
    let ours = path.starts_with(&format!("{}/", c.org.slug)) && !path.contains("..");
    let here = disk != crate::storage::LOCAL || node == c.db.device_id();
    let bytes = if ours && here { s.get_file(&disk, &path).await } else { None };
    match bytes {
        Some(b) => Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-store".into())], b).into_response()),
        None => {
            Ok(answer(StatusCode::NOT_FOUND, &clinicflow_domain::fhir::outcome("not-found", "This file is kept on another computer and is not copied here")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asked_strictly() {
        let a = parse("_type=Patient,Observation,Patient&_since=2026-01-01T00:00:00Z&_outputFormat=application/fhir%2Bndjson", true).unwrap();
        assert_eq!((a.kinds.len(), a.since), (2, Some(1_767_225_600_000)));
        assert_eq!(parse("", false).unwrap().kinds.len(), fhir::TYPES.len());
        assert!(parse("", true).unwrap().kinds.iter().all(|k| fhir::of_patient(k)));
        for (q, p) in [("_type=Invoice", false), ("_type=Location", true), ("_since=yesterday", false), ("_typeFilter=x", false), ("_outputFormat=csv", false)]
        {
            assert!(parse(q, p).is_err(), "{q}");
        }
    }
}
