//! AI assistants (port step 16): signing in like Claude does, what an assistant sees and may change, and how it ends.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use clinicflow_store::repo::demo;
use common::Web;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MODULES: &str = "booking,reception,billing,pharmacy,laboratory,radiology,ai_connectors";
const BACK: &str = "https://claude.ai/api/mcp/auth_callback";

fn root(w: &Web) -> String {
    w.at.trim_end_matches("/api").to_owned()
}

fn plain() -> reqwest::Client {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

/// Register, ask, approve; gives the client id and the code (or the error it came back with).
async fn connect(w: &Web, user: &str, name: &str, scope: &str, may_write: bool) -> (String, HashMap<String, String>) {
    let c = plain();
    let r = c.post(format!("{}/oauth/register", root(w))).json(&json!({"client_name": name, "redirect_uris": [BACK], "token_endpoint_auth_method": "none"}));
    let r = r.send().await.unwrap();
    assert_eq!(r.status(), 201);
    let id = r.json::<Value>().await.unwrap()["client_id"].as_str().unwrap().to_owned();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest("a-long-enough-verifier-for-this-test-0123456789"));
    let q = [
        ("response_type", "code"),
        ("client_id", &id),
        ("redirect_uri", BACK),
        ("state", "s 1"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("scope", scope),
    ];
    let r = c.get(format!("{}/oauth/authorize", root(w))).query(&q).send().await.unwrap();
    let to = r.headers()["location"].to_str().unwrap().to_owned();
    let request = url::form_urlencoded::parse(to.split_once("/connect#").unwrap().1.as_bytes()).next().unwrap().1.into_owned();
    let asked = w.data(user, "/ai/request", Some(json!({"request": request}))).await;
    assert_eq!(asked["app"], name, "{asked}");
    let go = w.data(user, "/ai/approve", Some(json!({"request": request, "may_write": may_write}))).await["go"].as_str().unwrap().to_owned();
    assert!(go.starts_with(BACK), "{go}");
    let q = url::Url::parse(&go).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect::<HashMap<_, _>>();
    assert_eq!(q["state"], "s 1");
    (id, q)
}

async fn token(w: &Web, form: &[(&str, &str)]) -> (u16, Value) {
    let r = plain().post(format!("{}/oauth/token", root(w))).form(form).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}

async fn rpc(w: &Web, token: &str, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let r = plain().post(format!("{}/mcp", root(w))).bearer_auth(token).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200, "{method}");
    r.json().await.unwrap()
}

/// (it failed, what it said)
async fn tool(w: &Web, token: &str, name: &str, args: Value) -> (bool, Value) {
    let v = rpc(w, token, "tools/call", json!({"name": name, "arguments": args})).await;
    let r = &v["result"];
    assert!(r.is_object(), "{name}: {v}");
    (r["isError"].as_bool().unwrap(), serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_like_claude() {
    let w = Web::start("ai_sign_in", MODULES).await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let desk = w.sign_in("reception@demo", demo::PASSWORD).await;
    let c = plain();

    // Where to sign in is told by the refusal itself.
    let r = c.post(format!("{}/mcp", root(&w))).json(&json!({})).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let more = r.headers()["www-authenticate"].to_str().unwrap().to_owned();
    let at = more.split('"').nth(1).unwrap().to_owned();
    let v: Value = c.get(&at).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["resource"], format!("{}/mcp", v["authorization_servers"][0].as_str().unwrap()));
    let v: Value = c.get(format!("{}/.well-known/oauth-authorization-server", root(&w))).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(c.get(format!("{}/mcp", root(&w))).send().await.unwrap().status(), 405);

    // Someone else's address is refused at both steps, without a redirect.
    let r = c.post(format!("{}/oauth/register", root(&w))).json(&json!({"redirect_uris": ["http://evil.example/cb"]})).send().await.unwrap();
    assert_eq!(r.status(), 400);
    let (id, got) = connect(&w, &owner, "Claude", "", true).await;
    let r =
        c.get(format!("{}/oauth/authorize", root(&w))).query(&[("client_id", id.as_str()), ("redirect_uri", "https://claude.ai/other")]).send().await.unwrap();
    assert_eq!(r.status(), 400);

    // The code works once, and only with the right proof.
    let code = got["code"].as_str();
    let form = |v| [("grant_type", "authorization_code"), ("client_id", id.as_str()), ("code", code), ("redirect_uri", BACK), ("code_verifier", v)];
    assert_eq!(token(&w, &form("wrong")).await.0, 400);
    let (s, t) = token(&w, &form("a-long-enough-verifier-for-this-test-0123456789")).await;
    assert_eq!((s, t["scope"].as_str()), (200, Some("clinicflow:read clinicflow:write")), "{t}");
    assert_eq!(token(&w, &form("a-long-enough-verifier-for-this-test-0123456789")).await.0, 400, "used");

    // Refreshing changes both tokens; the old access token stops at once.
    let (first, refresh) = (t["access_token"].as_str().unwrap().to_owned(), t["refresh_token"].as_str().unwrap().to_owned());
    let again = [("grant_type", "refresh_token"), ("client_id", id.as_str()), ("refresh_token", refresh.as_str())];
    let (s, t) = token(&w, &again).await;
    assert_eq!(s, 200, "{t}");
    let access = t["access_token"].as_str().unwrap().to_owned();
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(c.post(format!("{}/mcp", root(&w))).bearer_auth(&first).json(&hello).send().await.unwrap().status(), 401);
    assert_eq!(rpc(&w, &access, "ping", json!({})).await["result"], json!({}));
    // The old refresh token: refused, and after a minute it ends the connection.
    assert_eq!(token(&w, &again).await.0, 400);
    rpc(&w, &access, "ping", json!({})).await;
    sqlx::query("UPDATE ai_connections SET refreshed_at = refreshed_at - 61000").execute(w.db.pool()).await.unwrap();
    assert_eq!(token(&w, &again).await.0, 400);
    assert_eq!(c.post(format!("{}/mcp", root(&w))).bearer_auth(&access).json(&hello).send().await.unwrap().status(), 401, "stolen");

    // Reception may not connect one until the company allows it; an ordinary sign-in token is no assistant's token.
    assert_eq!(w.call(&desk, "/ai", None).await.0, 403);
    assert_eq!(c.post(format!("{}/mcp", root(&w))).bearer_auth(&owner).json(&hello).send().await.unwrap().status(), 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_it_may_do() {
    let w = Web::start("ai_tools", MODULES).await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let make = |write: bool| json!({"name": "My helper", "days": 30, "may_write": write});
    let key = w.data(&owner, "/ai/tokens", Some(make(true))).await["token"].as_str().unwrap().to_owned();
    let look = w.data(&owner, "/ai/tokens", Some(make(false))).await["token"].as_str().unwrap().to_owned();
    assert_ne!(w.call(&owner, "/ai/tokens", Some(json!({"name": "x", "days": 9999}))).await.0, 200);

    let v = rpc(&w, &key, "initialize", json!({"protocolVersion": "2025-03-26"})).await;
    assert_eq!(v["result"]["protocolVersion"], "2025-03-26");
    let names = |v: &Value| v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let (all, read) = (names(&rpc(&w, &key, "tools/list", json!({})).await), names(&rpc(&w, &look, "tools/list", json!({})).await));
    assert!(all.contains(&"create_bill".into()) && !read.contains(&"create_bill".into()) && read.contains(&"get_patient".into()));
    assert!(rpc(&w, &look, "tools/call", json!({"name": "create_bill", "arguments": {}})).await["error"].is_object());

    let (bad, me) = tool(&w, &key, "get_current_user", json!({})).await;
    assert!(!bad && me["may_make_changes"] == true && !me["clinics"].as_array().unwrap().is_empty(), "{me}");

    // Every reading tool answers.
    let (_, doctors) = tool(&w, &key, "list_doctors", json!({})).await;
    let doctor = doctors[0]["id"].as_str().unwrap().to_owned();
    let clinic = me["clinics"][0]["id"].as_str().unwrap().to_owned();
    for (name, args) in [
        ("list_bookings", json!({})),
        ("check_availability", json!({"doctor": doctor, "clinic": clinic, "date": me["today"]})),
        ("list_waitlist", json!({})),
        ("list_booking_requests", json!({})),
        ("list_todays_visits", json!({})),
        ("show_queue", json!({})),
        ("list_bills", json!({"status": "due"})),
        ("who_owes", json!({})),
        ("day_collections", json!({})),
        ("payouts_due", json!({})),
        ("lab_worklist", json!({"stage": "collect"})),
        ("scan_worklist", json!({"stage": "book"})),
        ("search_medicines", json!({"q": "para"})),
        ("list_stock", json!({"filter": "low"})),
        ("reorder_suggestions", json!({})),
        ("list_suppliers", json!({})),
        ("list_purchase_orders", json!({})),
        ("run_report", json!({"report": "summary", "period": "last_30_days"})),
        ("run_report", json!({"report": "doctors", "from": "2026-01-01", "to": "2026-03-31"})),
    ] {
        let (bad, v) = tool(&w, &key, name, args).await;
        assert!(!bad, "{name}: {v}");
    }

    // A patient: made, found, opened (and that is on record), one detail changed without losing the others.
    let new = json!({"given_name": "Asha", "family_name": "Nair", "phone": "9847011111", "gender": "female", "birth_date": "1990-05-01", "city": "Kochi"});
    let (bad, p) = tool(&w, &key, "create_patient", new).await;
    assert!(!bad, "{p}");
    let (_, found) = tool(&w, &key, "search", json!({"query": "Asha"})).await;
    let hit = found["results"].as_array().unwrap().iter().find(|r| r["type"] == "patient").unwrap().clone();
    let id = hit["record_id"].as_str().unwrap().to_owned();
    let (bad, v) = tool(&w, &key, "fetch", json!({"id": hit["id"]})).await;
    assert!(!bad && v["text"].as_str().unwrap().contains("Kochi"), "{v}");
    assert!(w.data(&owner, &format!("/patients/{id}/access"), None).await.to_string().contains("open"));
    let (bad, v) = tool(&w, &key, "update_patient", json!({"patient_id": id, "email": "asha@example.com"})).await;
    assert!(!bad, "{v}");
    let now = w.data(&owner, &format!("/patients/{id}/record"), None).await;
    let kept = (&now["patient"]["email"], &now["patient"]["family_name"], &now["patient"]["birth_date"], &now["address"]["city"]);
    assert_eq!(kept, (&json!("asha@example.com"), &json!("Nair"), &json!("1990-05-01"), &json!("Kochi")), "{now}");

    // A bill: the same one twice in a row is refused, and it can be paid.
    let (_, services) = tool(&w, &key, "list_services", json!({})).await;
    let service = services.as_array().unwrap().iter().find(|s| s["price"].as_i64().unwrap_or(0) > 0).unwrap_or(&services[0])["id"].clone();
    let bill = json!({"patient_id": id, "extra": [{"service_id": service, "quantity": 1}]});
    let (bad, b) = tool(&w, &key, "create_bill", bill.clone()).await;
    assert!(!bad, "{b}");
    let (bad, v) = tool(&w, &key, "create_bill", bill).await;
    assert!(bad && v["error"].as_str().unwrap().contains("already made"), "{v}");
    let (bad, v) = tool(&w, &key, "record_payment", json!({"id": b["invoice_id"], "method": "upi", "reference": "UTR1"})).await;
    assert!(!bad && v["amount"] == b["total"], "{v}");

    // Not in the list, not a field, not an id: all refused.
    assert!(rpc(&w, &key, "tools/call", json!({"name": "void_bill"})).await["error"].is_object());
    assert!(tool(&w, &key, "get_patient", json!({"patient_id": "../platform/companies"})).await.0);
    assert!(tool(&w, &key, "get_patient", json!({"patient_id": id, "open": "false"})).await.0);

    // What it did is listed; stopping it ends it at once.
    let list = w.data(&owner, "/ai", None).await;
    assert!(list["address"].as_str().unwrap().ends_with("/mcp") && list["list"].as_array().unwrap().len() == 2, "{list}");
    let c = list["list"].as_array().unwrap().iter().find(|c| c["may_write"] == 1).unwrap().clone();
    let did = w.data(&owner, &format!("/ai/connections/{}/calls", c["id"].as_str().unwrap()), None).await;
    assert!(did.to_string().contains("create_bill") && !did.to_string().contains("Asha"), "{did}");
    w.data(&owner, &format!("/ai/connections/{}/stop", c["id"].as_str().unwrap()), Some(json!({}))).await;
    let r = plain().post(format!("{}/mcp", root(&w))).bearer_auth(&key).json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).send().await.unwrap();
    assert_eq!(r.status(), 401);

    // Reception, once allowed: desk work, but no reports, stock or doctors' shares.
    let roles = w.data(&owner, "/admin/roles", None).await;
    let mut may = roles["roles"].as_array().unwrap().iter().find(|r| r["key"] == "receptionist").unwrap()["permissions"].clone();
    may.as_array_mut().unwrap().push(json!("ai.connect"));
    w.data(&owner, "/admin/roles/receptionist", Some(json!({"permissions": may}))).await;
    let desk = w.sign_in("reception@demo", demo::PASSWORD).await;
    let key = w.data(&desk, "/ai/tokens", Some(make(true))).await["token"].as_str().unwrap().to_owned();
    let tools = names(&rpc(&w, &key, "tools/list", json!({})).await);
    assert!(tools.contains(&"book_appointment".into()) && !tools.contains(&"payouts_due".into()) && !tools.contains(&"list_stock".into()), "{tools:?}");
    assert!(tool(&w, &key, "run_report", json!({"report": "summary"})).await.0);
    let mine = w.data(&desk, "/ai", None).await;
    assert!(mine["everyone"] == false && mine["list"].as_array().unwrap().len() == 1, "only their own: {mine}");
}
