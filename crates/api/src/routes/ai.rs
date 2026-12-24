//! AI assistants (port step 16): Settings › AI assistants, the sign-in an assistant goes through (OAuth 2.1 with PKCE,
//! apps register themselves), and `POST /mcp`. What an assistant may do is in `crate::assistant`.

use super::fhir::origin;
use crate::assistant::message;
use crate::auth::{Assistant, open_for_staff};
use crate::error::ApiResult;
use crate::{ApiError, AppState, Auth};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use clinicflow_domain::roles::Permission;
use clinicflow_store::now_ms;
use clinicflow_store::repo::ai::{self, Approved, Client, Live};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use url::Url;

const MODULE: &str = "ai_connectors";
const WRITE: &str = "clinicflow:write";
const SCOPES: [&str; 2] = ["clinicflow:read", WRITE];
/// How long the consent page may stay open.
const TICKET_FOR: i64 = 30 * 60_000;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/ai", get(show))
        .route("/ai/tokens", post(token_new))
        .route("/ai/connections/{id}/stop", post(stop))
        .route("/ai/connections/{id}/calls", get(calls))
        .route("/ai/request", post(request))
        .route("/ai/approve", post(approve))
        .route("/ai/deny", post(deny))
}

/// Outside `/api`: where assistants look.
pub fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/mcp", post(mcp))
        .route("/.well-known/oauth-protected-resource", get(resource_metadata))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource_metadata))
        .route("/.well-known/oauth-authorization-server", get(server_metadata))
        .route("/oauth/register", post(register))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
        .layer(DefaultBodyLimit::max(256 * 1024))
}

fn ok<T: Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"data": v})))
}

fn base(s: &AppState, h: &HeaderMap) -> String {
    s.whatsapp.public_url().map(str::to_owned).unwrap_or_else(|| origin(h))
}

// ---------------------------------------------------------------- Settings

fn may(a: &Auth) -> Result<(), ApiError> {
    a.module(MODULE)?;
    a.require(Permission::AiConnect)
}

/// Company administrators see and stop everyone's; others their own.
fn whose(a: &Auth) -> Option<&str> {
    let company = a.user.roles.iter().any(|r| r == "company_admin");
    (!company).then_some(a.user.id.as_str())
}

async fn show(State(s): State<AppState>, a: Auth, h: HeaderMap) -> ApiResult<Json<Value>> {
    may(&a)?;
    let base = base(&s, &h);
    ok(
        json!({"address": format!("{base}/mcp"), "online": base.starts_with("https://"), "everyone": whose(&a).is_none(), "me": a.user.id, "list": ai::list(&a.db, whose(&a)).await?}),
    )
}

#[derive(Deserialize)]
struct NewToken {
    name: String,
    days: i64,
    #[serde(default)]
    may_write: bool,
}

/// The ClinicFlow team helping inside a company never connects an assistant to it.
fn own_hand(a: &Auth) -> Result<(), ApiError> {
    if a.user.helper.is_some() { Err(ApiError::forbidden("Only the person can connect their own assistant")) } else { Ok(()) }
}

async fn token_new(a: Auth, Json(n): Json<NewToken>) -> ApiResult<Json<Value>> {
    may(&a)?;
    own_hand(&a)?;
    ok(json!({"token": ai::personal(&a.db, &a.tenant.slug, &a.user.id, &n.name, n.days, n.may_write).await?}))
}

async fn stop(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    may(&a)?;
    ai::stop(&a.db, &id, whose(&a)).await?;
    ok(true)
}

async fn calls(a: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    may(&a)?;
    ok(ai::calls(&a.db, &id, whose(&a)).await?)
}

// ---------------------------------------------------------------- the consent page

/// What the app asked for, sealed, while the person reads the consent page.
#[derive(Serialize, Deserialize)]
struct Ticket {
    client: String,
    redirect: String,
    state: Option<String>,
    challenge: String,
    write: bool,
    until: i64,
}

#[derive(Deserialize)]
struct Asked {
    request: String,
    #[serde(default)]
    may_write: bool,
}

async fn open(s: &AppState, sealed: &str) -> Result<(Ticket, Client), ApiError> {
    let ended = || ApiError::invalid("This request has ended. Start again in the assistant.");
    let t: Ticket = s.tenants.sealer().open(sealed).ok().and_then(|p| serde_json::from_str(&p).ok()).ok_or_else(ended)?;
    if t.until < now_ms() {
        return Err(ended());
    }
    let c = ai::client(s.tenants.control(), &t.client).await.map_err(|_| ended())?;
    Ok((t, c))
}

async fn request(State(s): State<AppState>, a: Auth, Json(b): Json<Asked>) -> ApiResult<Json<Value>> {
    let (t, c) = open(&s, &b.request).await?;
    let why = may(&a).and_then(|()| own_hand(&a)).err().map(|e| e.message);
    let goes_to = Url::parse(&t.redirect).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| "an app on this device".into());
    ok(
        json!({"app": shown_name(&c.name, &t.redirect), "goes_to": goes_to, "wants_write": t.write, "user": a.user.name, "company": a.tenant.name, "not_allowed": why}),
    )
}

fn back(t: &Ticket, issuer: &str, with: (&str, &str)) -> Result<String, ApiError> {
    let mut u = Url::parse(&t.redirect).map_err(|_| ApiError::invalid("The app's address is not valid"))?;
    let mut q = u.query_pairs_mut();
    q.append_pair(with.0, with.1).append_pair("iss", issuer);
    if let Some(st) = &t.state {
        q.append_pair("state", st);
    }
    drop(q);
    Ok(u.into())
}

async fn approve(State(s): State<AppState>, a: Auth, h: HeaderMap, Json(b): Json<Asked>) -> ApiResult<Json<Value>> {
    may(&a)?;
    own_hand(&a)?;
    let (t, c) = open(&s, &b.request).await?;
    let name = shown_name(&c.name, &t.redirect);
    let yes = Approved { client: &c, name: &name, redirect_uri: &t.redirect, challenge: &t.challenge, may_write: t.write && b.may_write };
    let code = ai::approve(&a.db, &a.tenant.slug, &a.user.id, &yes).await?;
    ok(json!({"go": back(&t, &base(&s, &h), ("code", &code))?}))
}

async fn deny(State(s): State<AppState>, _a: Auth, h: HeaderMap, Json(b): Json<Asked>) -> ApiResult<Json<Value>> {
    let (t, _) = open(&s, &b.request).await?;
    ok(json!({"go": back(&t, &base(&s, &h), ("error", "access_denied"))?}))
}

/// Names an app may only use when it answers to that company's own address.
const KNOWN: &[(&[&str], &[&str])] = &[
    (&["claude", "anthropic"], &["claude.ai", "claude.com", "anthropic.com"]),
    (&["chatgpt", "openai"], &["chatgpt.com", "openai.com"]),
    (&["gemini", "google"], &["google.com", "googleusercontent.com"]),
    (&["cursor"], &["cursor.com", "cursor.sh"]),
    (&["copilot", "microsoft", "github"], &["github.com", "microsoft.com", "visualstudio.com"]),
    (&["clinicflow", "quikpair"], &["quikpair.com"]),
];

fn local(host: &str) -> bool {
    matches!(host.trim_matches(['[', ']']), "localhost" | "127.0.0.1" | "::1")
}

/// Anyone can register any name, so a false one shows as unverified.
fn shown_name(name: &str, redirect: &str) -> String {
    let Ok(u) = Url::parse(redirect) else { return "Unverified app".into() };
    let host = u.host_str().unwrap_or_default().to_lowercase();
    if u.scheme() != "https" || local(&host) {
        // An app on the person's own computer or phone cannot be checked.
        return name.to_owned();
    }
    let small = name.to_lowercase();
    let own = |hosts: &[&str]| hosts.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")));
    if KNOWN.iter().any(|(names, hosts)| names.iter().any(|n| small.contains(n)) && !own(hosts)) { format!("Unverified app ({host})") } else { name.to_owned() }
}

fn good_address(uri: &str) -> bool {
    let Ok(u) = Url::parse(uri) else { return false };
    let host = u.host_str().unwrap_or_default();
    u.fragment().is_none()
        && u.username().is_empty()
        && match u.scheme() {
            "https" => !host.is_empty(),
            "http" => local(host),
            // A phone or desktop app's own scheme, such as cursor://
            other => !["javascript", "data", "file", "vbscript", "blob", "about", "ftp", "ws", "wss", "view-source"].contains(&other),
        }
}

/// Exactly as registered; an app on the same computer may use any port.
fn registered(list: &[String], uri: &str) -> bool {
    if list.iter().any(|r| r == uri) {
        return true;
    }
    let Ok(u) = Url::parse(uri) else { return false };
    u.scheme() == "http"
        && u.host_str().is_some_and(local)
        && list
            .iter()
            .filter_map(|r| Url::parse(r).ok())
            .any(|r| r.scheme() == "http" && r.host_str() == u.host_str() && r.path() == u.path() && r.query() == u.query())
}

// ---------------------------------------------------------------- OAuth

async fn resource_metadata(State(s): State<AppState>, h: HeaderMap) -> Json<Value> {
    let b = base(&s, &h);
    Json(
        json!({"resource": format!("{b}/mcp"), "authorization_servers": [b], "scopes_supported": SCOPES, "bearer_methods_supported": ["header"], "resource_name": "ClinicFlow"}),
    )
}

async fn server_metadata(State(s): State<AppState>, h: HeaderMap) -> Json<Value> {
    let b = base(&s, &h);
    Json(json!({
        "issuer": b,
        "authorization_endpoint": format!("{b}/oauth/authorize"),
        "token_endpoint": format!("{b}/oauth/token"),
        "registration_endpoint": format!("{b}/oauth/register"),
        "revocation_endpoint": format!("{b}/oauth/revoke"),
        "scopes_supported": SCOPES,
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
    }))
}

/// Errors as OAuth wants them.
fn no(status: StatusCode, code: &str, why: impl Into<String>) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error": code, "error_description": why.into()}))).into_response()
}

#[derive(Deserialize)]
struct Register {
    redirect_uris: Vec<String>,
    #[serde(default)]
    client_name: String,
    token_endpoint_auth_method: Option<String>,
}

async fn register(State(s): State<AppState>, body: Bytes) -> Response {
    let bad = |code, m: &str| no(StatusCode::BAD_REQUEST, code, m);
    let Ok(r) = serde_json::from_slice::<Register>(&body) else { return bad("invalid_client_metadata", "Send JSON with redirect_uris") };
    if r.redirect_uris.is_empty() || r.redirect_uris.len() > 10 || r.redirect_uris.iter().any(|u| u.len() > 500 || !good_address(u)) {
        return bad("invalid_redirect_uri", "redirect_uris must be https, http on this computer, or an app's own scheme");
    }
    let method = r.token_endpoint_auth_method.unwrap_or_else(|| "none".into());
    if !["none", "client_secret_post", "client_secret_basic"].contains(&method.as_str()) {
        return bad("invalid_client_metadata", "Unknown token_endpoint_auth_method");
    }
    let name: String = r.client_name.chars().filter(|c| !c.is_control()).take(80).collect();
    let name = if name.trim().is_empty() { "An app".to_owned() } else { name.trim().to_owned() };
    match ai::register(s.tenants.control(), &name, &r.redirect_uris, method != "none").await {
        Ok((id, secret)) => {
            let mut v = json!({"client_id": id, "client_id_issued_at": now_ms() / 1000, "client_name": name, "redirect_uris": r.redirect_uris,
                "token_endpoint_auth_method": method, "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"]});
            if let Some(k) = secret {
                v["client_secret"] = json!(k);
                v["client_secret_expires_at"] = json!(0);
            }
            (StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
        }
        Err(clinicflow_store::StoreError::Conflict(m)) => no(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable", m),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// Checks what the app asks and hands over to the consent page. A wrong app or address never gets a redirect.
async fn authorize(State(s): State<AppState>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let g = |k: &str| q.get(k).map(String::as_str).unwrap_or_default();
    let page = |m: &str| {
        let html = format!(
            "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>ClinicFlow</title><body style='font:16px system-ui;margin:15vh auto;max-width:26rem;padding:0 1rem'><h1 style='font-size:1.3rem'>This assistant could not be connected</h1><p>{m}</p>"
        );
        (StatusCode::BAD_REQUEST, Html(html)).into_response()
    };
    let Ok(c) = ai::client(s.tenants.control(), g("client_id")).await else {
        return page("ClinicFlow does not know this app. Remove the connector in the assistant and add it again.");
    };
    if !registered(&c.redirect_uris, g("redirect_uri")) {
        return page("The app asked to return to an address it did not register.");
    }
    let base = base(&s, &h);
    let scope = g("scope");
    let t = Ticket {
        client: c.client_id,
        redirect: g("redirect_uri").into(),
        state: q.get("state").cloned(),
        challenge: g("code_challenge").into(),
        write: scope.is_empty() || scope.split(' ').any(|x| x == WRITE),
        until: now_ms() + TICKET_FOR,
    };
    let resource = g("resource").trim_end_matches('/').to_lowercase();
    let wrong = if g("response_type") != "code" {
        Some("unsupported_response_type")
    } else if g("code_challenge_method") != "S256" || t.challenge.len() != 43 {
        Some("invalid_request")
    } else if !resource.is_empty() && resource != base.to_lowercase() && resource != format!("{base}/mcp").to_lowercase() {
        Some("invalid_target")
    } else {
        None
    };
    if let Some(e) = wrong {
        return back(&t, &base, ("error", e)).map(|u| Redirect::to(&u).into_response()).unwrap_or_else(IntoResponse::into_response);
    }
    match s.tenants.sealer().seal(&json!(t).to_string()) {
        Ok(sealed) => {
            let q = url::form_urlencoded::Serializer::new(String::new()).append_pair("request", &sealed).finish();
            // After the `#`, so it stays out of server logs.
            Redirect::to(&format!("/connect#{q}")).into_response()
        }
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// The app, from the form or the `Authorization: Basic` header.
async fn who_asks(s: &AppState, h: &HeaderMap, f: &HashMap<String, String>) -> Result<Client, Response> {
    let bad = || no(StatusCode::UNAUTHORIZED, "invalid_client", "Unknown app or wrong secret");
    let basic = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Basic ")).and_then(|v| STANDARD.decode(v).ok());
    let plain = |v: &str| url::form_urlencoded::parse(format!("v={v}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default();
    let basic = basic.and_then(|b| String::from_utf8(b).ok()).and_then(|b| b.split_once(':').map(|(i, k)| (plain(i), plain(k))));
    let (id, secret) = basic.map(|(i, k)| (i, Some(k))).unwrap_or_else(|| (f.get("client_id").cloned().unwrap_or_default(), f.get("client_secret").cloned()));
    let c = ai::client(s.tenants.control(), &id).await.map_err(|_| bad())?;
    if c.secret_ok(secret.as_deref()) { Ok(c) } else { Err(bad()) }
}

/// The company's database for one of our tokens; the company must have the module and be open.
async fn company(s: &AppState, token: &str, prefix: &str) -> Option<(clinicflow_store::Tenant, clinicflow_store::Db)> {
    let (slug, _) = token.strip_prefix(prefix)?.split_once('.')?;
    let t = s.tenants.by_slug(slug).await.ok()?;
    if open_for_staff(&t).is_err() || !t.has_module(MODULE) {
        return None;
    }
    let db = s.tenants.db(&t).await.ok()?;
    Some((t, db))
}

async fn token(State(s): State<AppState>, h: HeaderMap, axum::Form(f): axum::Form<HashMap<String, String>>) -> Response {
    let c = match who_asks(&s, &h, &f).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let g = |k: &str| f.get(k).map(String::as_str).unwrap_or_default();
    let bad = |m: &str| no(StatusCode::BAD_REQUEST, "invalid_grant", m);
    let made = match g("grant_type") {
        "authorization_code" => {
            let Some((t, db)) = company(&s, g("code"), ai::CODE).await else { return bad("Unknown authorization code") };
            let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(g("code_verifier")));
            ai::exchange(s.tenants.control(), &db, &t.slug, &c, g("code"), &proof, f.get("redirect_uri").map(String::as_str)).await
        }
        "refresh_token" => {
            let Some((t, db)) = company(&s, g("refresh_token"), ai::REFRESH).await else { return bad("The refresh token is invalid, expired or revoked") };
            ai::refresh(s.tenants.control(), &db, &t.slug, &c, g("refresh_token")).await
        }
        _ => return no(StatusCode::BAD_REQUEST, "unsupported_grant_type", "Use authorization_code or refresh_token"),
    };
    match made {
        Ok(t) => {
            let scope = if t.may_write { SCOPES.join(" ") } else { SCOPES[0].into() };
            let v = json!({"access_token": t.access, "token_type": "Bearer", "expires_in": ai::ACCESS_SECONDS, "refresh_token": t.refresh, "scope": scope});
            ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
        }
        Err(clinicflow_store::StoreError::Invalid(m)) => bad(&m),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// Always 200, as the standard says, so nobody can test tokens here.
async fn revoke(State(s): State<AppState>, h: HeaderMap, axum::Form(f): axum::Form<HashMap<String, String>>) -> Response {
    if let Err(r) = who_asks(&s, &h, &f).await {
        return r;
    }
    let t = f.get("token").map(String::as_str).unwrap_or_default();
    for prefix in [ai::ACCESS, ai::REFRESH] {
        if let Some((_, db)) = company(&s, t, prefix).await
            && let Err(e) = ai::revoke(&db, t).await
        {
            return ApiError::from(e).into_response();
        }
    }
    StatusCode::OK.into_response()
}

// ---------------------------------------------------------------- MCP

async fn signed_in(s: &AppState, h: &HeaderMap) -> Option<(Assistant, Live)> {
    let token = h.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")?;
    let (tenant, db) = company(s, token, ai::ACCESS).await?;
    let (c, user) = ai::by_token(&db, token).await.ok()?;
    let db = db.acting(&user.id);
    Some((Assistant { tenant, db, user }, c))
}

const MAX_BATCH: usize = 20;

/// One message or a small batch in, plain JSON out. No sessions and nothing sent on our own.
async fn mcp(State(s): State<AppState>, h: HeaderMap, body: Bytes) -> Response {
    let Some((who, c)) = signed_in(&s, &h).await else {
        let more = format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"{}\"", base(&s, &h), SCOPES.join(" "));
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, more)], Json(json!({"error": "invalid_token"}))).into_response();
    };
    let bad = |m: &str| (StatusCode::BAD_REQUEST, Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": m}}))).into_response();
    let Ok(v) = serde_json::from_slice::<Value>(&body) else { return bad("Not JSON") };
    let answer = match v {
        Value::Array(list) if list.is_empty() || list.len() > MAX_BATCH => return bad("Send 1 to 20 messages at a time"),
        Value::Array(list) => {
            let mut out = Vec::new();
            for m in &list {
                out.extend(message(&s, &who, &c, m).await);
            }
            (!out.is_empty()).then_some(Value::Array(out))
        }
        one => message(&s, &who, &c, &one).await,
    };
    match answer {
        Some(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_names() {
        assert!(good_address("https://claude.ai/api/mcp/auth_callback") && good_address("http://127.0.0.1:33418/cb") && good_address("cursor://auth/cb"));
        assert!(!good_address("http://example.com/cb") && !good_address("javascript:alert(1)") && !good_address("https://a.com/#x"));
        let list = vec!["http://localhost/cb".to_owned(), "https://claude.ai/cb".to_owned()];
        assert!(registered(&list, "http://localhost:5000/cb") && registered(&list, "https://claude.ai/cb"));
        assert!(!registered(&list, "http://localhost:5000/other") && !registered(&list, "https://claude.ai/cb?x=1"));
        assert_eq!(shown_name("Claude", "https://claude.ai/cb"), "Claude");
        assert_eq!(shown_name("Claude", "https://claude.ai.evil.example/cb"), "Unverified app (claude.ai.evil.example)");
        assert_eq!(shown_name("My helper", "https://helper.example/cb"), "My helper");
    }
}
