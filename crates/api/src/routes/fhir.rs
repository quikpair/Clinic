//! FHIR R4, read-only, for other systems (port step 9c), under `/fhir/r4`. Its own keys (`Authorization: Bearer
//! fhir.<company>.<secret>`), made by a company administrator in Settings › Data sharing; staff tokens do not work here
//! and keys work nowhere else. Every answer is `application/fhir+json`, errors included.

use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_domain::fhir::{instant, outcome, since};
use clinicflow_store::repo::fhir::{self, Org, Search};
use clinicflow_store::{Db, now_ms};
use serde::Deserialize;
use serde_json::{Value, json};

const MODULE: &str = "interoperability";
const MAX_COUNT: i64 = 100;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/fhir/r4/metadata", get(metadata))
        .route("/fhir/r4/{kind}", get(search))
        .route("/fhir/r4/{kind}/{id}", get(read))
        .route("/fhir/r4/{kind}/{id}/{operation}", get(operation))
        .route("/fhir-keys", get(keys).post(add_key))
        .route("/fhir-keys/{id}/remove", post(remove_key))
}

pub(super) fn answer(status: StatusCode, v: &Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/fhir+json; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], v.to_string()).into_response()
}

/// An error in FHIR's own form.
pub(super) struct Refused(ApiError);

impl<E: Into<ApiError>> From<E> for Refused {
    fn from(e: E) -> Refused {
        Refused(e.into())
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let code = match self.0.status {
            StatusCode::UNAUTHORIZED => "login",
            StatusCode::FORBIDDEN => "forbidden",
            StatusCode::NOT_FOUND => "not-found",
            StatusCode::INTERNAL_SERVER_ERROR => "exception",
            _ => "invalid",
        };
        answer(self.0.status, &outcome(code, &self.0.message))
    }
}

pub(super) type Fhir = Result<Response, Refused>;

pub(super) struct Caller {
    pub db: Db,
    pub org: Org,
    /// The key's name.
    pub who: String,
}

pub(super) async fn caller(s: &AppState, h: &HeaderMap) -> Result<Caller, ApiError> {
    let no = || ApiError::new(StatusCode::UNAUTHORIZED, "unauthenticated", "Send a valid access key: Authorization: Bearer fhir.<account>.<key>");
    let key = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer fhir.")).ok_or_else(no)?;
    let (slug, secret) = key.split_once('.').ok_or_else(no)?;
    let t = s.tenants.by_slug(slug).await.map_err(|_| no())?;
    if t.status != "active" || !t.has_module(MODULE) {
        return Err(no());
    }
    let db = s.tenants.db(&t).await?;
    let who = fhir::use_key(&db, secret).await.map_err(|_| no())?;
    Ok(Caller { db, org: Org { slug: t.slug, name: t.name }, who })
}

/// Where the caller reached us.
pub(super) fn origin(h: &HeaderMap) -> String {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).filter(|v| v.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)));
    let host = get("host").unwrap_or("localhost");
    let local = host.starts_with("localhost") || host.starts_with("127.0.0.1");
    format!("{}://{host}", get("x-forwarded-proto").unwrap_or(if local { "http" } else { "https" }))
}

/// For links in the answer.
pub(super) fn base(h: &HeaderMap) -> String {
    format!("{}/api/fhir/r4", origin(h))
}

pub(super) fn known(kind: &str) -> Result<(), ApiError> {
    if fhir::TYPES.contains(&kind) { Ok(()) } else { Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", format!("{kind} is not published here"))) }
}

async fn metadata(h: HeaderMap) -> Response {
    let resources: Vec<Value> = fhir::TYPES
        .iter()
        .map(|t| {
            let mut params = vec![json!({"name": "_id", "type": "token"}), json!({"name": "_lastUpdated", "type": "date"})];
            if fhir::of_patient(t) && *t != "Patient" {
                params.push(json!({"name": "patient", "type": "reference"}));
                params.push(json!({"name": "encounter", "type": "reference"}));
            }
            let mut r = json!({"type": t, "interaction": [{"code": "read"}, {"code": "search-type"}], "searchParam": params});
            if *t == "Patient" {
                r["operation"] = json!([{"name": "everything", "definition": "http://hl7.org/fhir/OperationDefinition/Patient-everything"},
                    {"name": "export", "definition": "http://hl7.org/fhir/uv/bulkdata/OperationDefinition/patient-export"}]);
            }
            r
        })
        .chain([json!({"type": "Binary", "interaction": [{"code": "read"}]})])
        .collect();
    let v = json!({
        "resourceType": "CapabilityStatement", "status": "active", "date": "2026-12-24", "kind": "instance", "fhirVersion": "4.0.1", "format": ["json"],
        "software": {"name": "ClinicFlow", "version": env!("CARGO_PKG_VERSION")}, "implementation": {"description": "ClinicFlow, read only", "url": base(&h)},
        "rest": [{"mode": "server", "security": {"description": "Bearer key made in ClinicFlow, Settings, Data sharing"}, "resource": resources,
            "operation": [{"name": "export", "definition": "http://hl7.org/fhir/uv/bulkdata/OperationDefinition/export"}]}],
    });
    answer(StatusCode::OK, &v)
}

/// `Patient/abc` or `abc`.
fn id_of(v: &str, kind: &str) -> String {
    v.strip_prefix(kind).and_then(|r| r.strip_prefix('/')).unwrap_or(v).to_owned()
}

/// An unknown filter is refused, not ignored: ignoring one would hand out more records than were asked for.
fn parse(kind: &str, query: &str) -> Result<Search, ApiError> {
    let bad = |m: String| ApiError::new(StatusCode::BAD_REQUEST, "invalid", m);
    let mut s = Search { count: 20, ..Default::default() };
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        let number = || v.parse::<i64>().ok().filter(|n| *n >= 0).ok_or_else(|| bad(format!("{k} must be a number")));
        match k.as_ref() {
            "_id" => s.id = Some(v.into()),
            "patient" | "subject" if fhir::of_patient(kind) && kind != "Patient" => s.patient = Some(id_of(&v, "Patient")),
            "encounter" if fhir::of_patient(kind) && kind != "Patient" => s.encounter = Some(id_of(&v, "Encounter")),
            "_lastUpdated" => s.updated.push(since(&v).ok_or_else(|| bad("Write _lastUpdated like ge2026-01-31 or gt2026-01-31T10:00:00Z".into()))?),
            "_count" => s.count = number()?.min(MAX_COUNT),
            "_offset" => s.offset = number()?,
            "_format" => {}
            other => return Err(bad(format!("{kind} cannot be searched by {other}"))),
        }
    }
    Ok(s)
}

fn entry(base: &str, r: Value, mode: &str) -> Value {
    json!({"fullUrl": format!("{base}/{}/{}", r["resourceType"].as_str().unwrap_or(""), r["id"].as_str().unwrap_or("")), "resource": r, "search": {"mode": mode}})
}

async fn search(State(s): State<AppState>, Path(kind): Path<String>, RawQuery(q): RawQuery, h: HeaderMap) -> Fhir {
    let c = caller(&s, &h).await?;
    known(&kind)?;
    let query = q.unwrap_or_default();
    let p = parse(&kind, &query)?;
    let f = fhir::search(&c.db, &c.org, &kind, &p, &c.who).await?;
    let base = base(&h);
    let kept: Vec<(String, String)> =
        url::form_urlencoded::parse(query.as_bytes()).filter(|(k, _)| k != "_offset" && k != "_count").map(|(k, v)| (k.into(), v.into())).collect();
    let link = |offset: i64| {
        let mut u = url::form_urlencoded::Serializer::new(String::new());
        u.extend_pairs(&kept).append_pair("_count", &p.count.to_string()).append_pair("_offset", &offset.to_string());
        format!("{base}/{kind}?{}", u.finish())
    };
    let mut links = vec![json!({"relation": "self", "url": link(p.offset)})];
    if p.count > 0 && p.offset + p.count < f.total {
        links.push(json!({"relation": "next", "url": link(p.offset + p.count)}));
    }
    let entries: Vec<Value> = f.resources.into_iter().map(|r| entry(&base, r, "match")).collect();
    let mut b = json!({"resourceType": "Bundle", "type": "searchset", "timestamp": instant(now_ms()), "total": f.total, "link": links});
    if !entries.is_empty() {
        b["entry"] = json!(entries);
    }
    Ok(answer(StatusCode::OK, &b))
}

async fn read(State(s): State<AppState>, Path((kind, id)): Path<(String, String)>, h: HeaderMap) -> Fhir {
    if kind == "Binary" {
        return super::fhir_export::binary(&s, &h, &id).await;
    }
    let c = caller(&s, &h).await?;
    known(&kind)?;
    Ok(answer(StatusCode::OK, &fhir::read(&c.db, &c.org, &kind, &id, &c.who).await?))
}

async fn operation(State(s): State<AppState>, Path((kind, id, op)): Path<(String, String, String)>, h: HeaderMap) -> Fhir {
    let c = caller(&s, &h).await?;
    if kind != "Patient" || op != "$everything" {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", format!("{op} is not offered here")).into());
    }
    let base = base(&h);
    let all = fhir::everything(&c.db, &c.org, &id, &c.who).await?;
    let total = all.len();
    let entries: Vec<Value> = all.into_iter().map(|r| entry(&base, r, "match")).collect();
    Ok(answer(StatusCode::OK, &json!({"resourceType": "Bundle", "type": "searchset", "timestamp": instant(now_ms()), "total": total, "entry": entries})))
}

// ---------------------------------------------------------------- keys (staff side)

async fn boss(a: &Auth) -> Result<(), ApiError> {
    a.module(MODULE)?;
    // A key reads every clinic's patients, so only someone over all of them may make one.
    if clinicflow_store::repo::admin::scope(&a.db, &a.user.id).await?.company_admin {
        Ok(())
    } else {
        Err(ApiError::forbidden("Only a company admin can share data"))
    }
}

async fn keys(a: Auth, h: HeaderMap) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    Ok(Json(json!({"data": {"address": base(&h), "keys": fhir::keys(&a.db).await?}})))
}

#[derive(Deserialize)]
struct NewKey {
    name: String,
}

async fn add_key(a: Auth, Json(b): Json<NewKey>) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    let secret = hex::encode(rand::random::<[u8; 32]>());
    fhir::add_key(&a.db, &b.name, &secret, &a.user.id).await?;
    Ok(Json(json!({"data": {"key": format!("fhir.{}.{secret}", a.tenant.slug)}})))
}

async fn remove_key(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    boss(&a).await?;
    fhir::remove_key(&a.db, &id).await?;
    Ok(Json(json!({"data": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_are_read_strictly() {
        let s = parse("Observation", "patient=Patient/p1&_count=500&_lastUpdated=ge2026-01-01&_offset=40").unwrap();
        assert_eq!((s.patient.as_deref(), s.count, s.offset, s.updated.len()), (Some("p1"), 100, 40, 1));
        assert_eq!(parse("Encounter", "encounter=e1").unwrap().encounter.as_deref(), Some("e1"));
        for (kind, q) in [
            ("Observation", "code=8480-6"),
            ("Patient", "name=asha"),
            ("Patient", "patient=p1"),
            ("Location", "patient=p1"),
            ("Patient", "_count=x"),
            ("Patient", "_lastUpdated=2026"),
        ] {
            assert!(parse(kind, q).is_err(), "{kind}?{q}");
        }
    }

    #[test]
    fn links_use_only_a_plain_host() {
        let mut h = HeaderMap::new();
        h.insert("host", "clinic.example.com".parse().unwrap());
        assert_eq!(base(&h), "https://clinic.example.com/api/fhir/r4");
        h.insert("host", "evil.com/x?y".parse().unwrap());
        assert!(!base(&h).contains("evil"));
    }
}
