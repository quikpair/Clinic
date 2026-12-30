//! Port step 1b: signing in through the real API. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_api::{AppState, router};
use clinicflow_notify::config::Config;
use clinicflow_notify::graph::FakeGraph;
use clinicflow_notify::pay::{FakeGateway, Payments};
use clinicflow_notify::reach::FakeReach;
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_store::repo::{demo, sign_in};
use clinicflow_store::{Db, Sealer, Tenants, platform};
use serde_json::{Value, json};
use std::sync::Arc;

struct Web {
    at: String,
    http: reqwest::Client,
}

impl Web {
    async fn call(&self, path: &str, token: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}/api{path}", self.at);
        let r = match body {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        let r = r.bearer_auth(token).header("user-agent", "Mozilla/5.0 (Windows NT 10.0) Chrome/140 Safari/537").send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn sign_in(&self, email: &str, password: &str) -> (u16, Value) {
        self.call("/auth/login", "", Some(json!({"clinic": "alshifa", "email": email, "password": password}))).await
    }
}

fn token(v: &Value) -> String {
    v["token"].as_str().unwrap().to_owned()
}

/// The second step of a super admin, whose sign-in opens every company.
async fn super_admin(web: &Web, tenants: &Tenants) {
    let control = tenants.control();
    let id = platform::add_admin(control, "root@x.in", "Root", "a-long-password").await.unwrap();
    platform::add_admin(control, "two@x.in", "Two", "another-long-one").await.unwrap();
    let sign_in = async |email: &str, password: &str| web.call("/platform/login", "", Some(json!({"email": email, "password": password}))).await.1;
    let root = token(&sign_in("root@x.in", "a-long-password").await);
    let two = token(&sign_in("two@x.in", "another-long-one").await);

    let start = async |password: &str| web.call("/platform/two-step/start", &root, Some(json!({"password": password}))).await;
    assert_eq!(start("not-my-password").await.0, 422);
    let s = start("a-long-password").await.1;
    assert!(s["data"]["qr"].as_str().unwrap().contains("<svg"));
    let sealed: String = sqlx::query_scalar("SELECT secret_sealed FROM two_step").fetch_one(control.pool()).await.unwrap();
    assert!(!sealed.contains(s["data"]["key"].as_str().unwrap()));
    assert!(sign_in("root@x.in", "a-long-password").await["token"].is_string(), "not on before the first code");
    assert_eq!(web.call("/platform/two-step/confirm", &root, Some(json!({"code": "12"}))).await.0, 422);
    let at = |later| sign_in::code_now(control, tenants.sealer(), &id, later);
    let on = web.call("/platform/two-step/confirm", &root, Some(json!({"code": at(-1).await.unwrap()}))).await;
    assert_eq!(on.0, 200, "{}", on.1);
    let spare = on.1["data"]["codes"][0].as_str().unwrap().to_owned();

    // The password alone opens nothing now.
    let half = sign_in("root@x.in", "a-long-password").await;
    assert!(half["token"].is_null() && half["admin"].is_null(), "{half}");
    let ticket = half["two_step"].as_str().unwrap().to_owned();
    for t in [ticket.clone(), format!("platform.{ticket}")] {
        assert_eq!(web.call("/platform/me", &t, None).await.0, 401);
    }
    let code = async |t: &str, c: &str| web.call("/platform/login/code", "", Some(json!({"ticket": t, "code": c}))).await;
    assert_eq!(code(&ticket, "000000").await.0, 422);
    let now = at(1).await.unwrap();
    let (st, v) = code(&ticket, &now).await;
    assert_eq!((st, web.call("/platform/me", &token(&v), None).await.0), (200, 200), "{v}");
    assert_eq!(code(&ticket, &now).await.0, 409, "a sign-in is finished once");
    let next = async || sign_in("root@x.in", "a-long-password").await["two_step"].as_str().unwrap().to_owned();
    let again = next().await;
    assert_eq!(code(&again, &now).await.0, 422, "a code works once");
    assert_eq!(code(&again, &spare).await.0, 200, "a kept code");
    assert_eq!(code(&next().await, &spare).await.0, 422, "and only once");
    let again = next().await;
    for _ in 0..5 {
        code(&again, "1").await;
    }
    assert_eq!(code(&again, "1").await.0, 409, "five wrong codes end it");
    // Someone switched off between the password and the code stays out.
    let (waiting, off) = (next().await, format!("/platform/admins/{id}/off"));
    assert_eq!(web.call(&off, &two, Some(json!({}))).await.0, 200);
    assert_eq!(code(&waiting, "1").await.0, 409);
    assert_eq!(web.call(&off.replace("/off", "/on"), &two, Some(json!({}))).await.0, 200);

    // Lost phone: another super admin turns it off, not oneself without the password.
    let root = token(&code(&next().await, on.1["data"]["codes"][1].as_str().unwrap()).await.1);
    let reset = format!("/platform/admins/{id}/two-step-off");
    assert_eq!(web.call(&reset, &root, Some(json!({}))).await.0, 409);
    assert_eq!(web.call("/platform/two-step/off", &root, Some(json!({"password": "not-my-password"}))).await.0, 422);
    let list = async || web.call("/platform/admins", &two, None).await.1["data"][0]["two_step"].clone();
    assert_eq!(list().await, 1);
    assert_eq!(web.call(&reset, &two, Some(json!({}))).await.0, 200);
    assert_eq!(list().await, 0);
    assert!(sign_in("root@x.in", "a-long-password").await["token"].is_string());
    let trail = web.call("/platform/audit", &two, None).await.1["data"].to_string();
    assert!(trail.contains("admin.two_step.on") && trail.contains("admin.two_step.off"));
}

#[tokio::test]
async fn signing_in() {
    let dir = std::env::temp_dir().join(format!("cf-sign-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&dir, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,reception", 1).await.unwrap();
    let db = tenants.db(&tenants.by_slug("alshifa").await.unwrap()).await.unwrap();
    demo::seed(&db).await.unwrap();
    let mail = Arc::new(FakeReach::default());
    let app = router(AppState {
        whatsapp: WhatsApp::new(Config::fake(), Arc::new(FakeGraph::default()), tenants.clone()).with_reach(
            None,
            Some(mail.clone()),
            Some("https://clinic.example/".into()),
        ),
        payments: Payments::new(Arc::new(FakeGateway::default()), tenants.clone(), None),
        abdm: clinicflow_abdm::Abdm::new(Arc::new(clinicflow_abdm::Fake::default()), tenants.clone()),
        tenants: tenants.clone(),
        max_discount_pct: 20,
        ui_dir: None,
        first_run_setup: false,
        files_dir: dir.join("files"),
        links: Default::default(),
        tickets: Default::default(),
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = Web { at: format!("http://{}", l.local_addr().unwrap()), http: reqwest::Client::new() };
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    super_admin(&web, &tenants).await;

    // Two devices; one signs the other out.
    let me = "reception@demo";
    let (one, two) = (token(&web.sign_in(me, demo::PASSWORD).await.1), token(&web.sign_in(me, demo::PASSWORD).await.1));
    let mine = web.call("/me/account", &one, None).await.1;
    assert_eq!(mine["data"]["devices"].as_array().unwrap().len(), 2);
    let other = mine["data"]["devices"].as_array().unwrap().iter().find(|d| d["this"] == false).unwrap().clone();
    assert_eq!(other["name"], "Chrome on Windows");
    // Someone else cannot sign that device out.
    let doctor = token(&web.sign_in("doctor@demo", demo::PASSWORD).await.1);
    web.call("/me/devices/sign-out", &doctor, Some(json!({"id": other["id"]}))).await;
    assert_eq!(web.call("/me", &two, None).await.0, 200);
    web.call("/me/devices/sign-out", &one, Some(json!({"id": other["id"]}))).await;
    assert_eq!(web.call("/me", &two, None).await.0, 401);

    // One's own password: the old one is asked for, and other devices are out.
    let two = token(&web.sign_in(me, demo::PASSWORD).await.1);
    assert_eq!(web.call("/me/password", &one, Some(json!({"old": "nope-nope", "new": "brand-new-1"}))).await.0, 422);
    assert_eq!(web.call("/me/password", &one, Some(json!({"old": demo::PASSWORD, "new": "short"}))).await.0, 422);
    assert_eq!(web.call("/me/password", &one, Some(json!({"old": demo::PASSWORD, "new": "brand-new-1"}))).await.0, 200);
    assert_eq!(web.call("/me", &one, None).await.0, 200);
    assert_eq!(web.call("/me", &two, None).await.0, 401);
    assert_eq!(web.sign_in(me, demo::PASSWORD).await.0, 422);

    // Two steps.
    let user: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'reception@demo'").fetch_one(db.pool()).await.unwrap();
    let s = web.call("/me/two-step/start", &one, Some(json!({"password": "brand-new-1"}))).await.1;
    assert!(s["data"]["qr"].as_str().unwrap().contains("<svg"));
    let sealed: String = sqlx::query_scalar("SELECT secret_sealed FROM two_step").fetch_one(db.pool()).await.unwrap();
    assert!(!sealed.contains(s["data"]["key"].as_str().unwrap()));
    assert!(web.sign_in(me, "brand-new-1").await.1["token"].is_string(), "not on before the first code");
    assert_eq!(web.call("/me/two-step/confirm", &one, Some(json!({"code": "12"}))).await.0, 422);
    let at = |later| sign_in::code_now(&db, tenants.sealer(), &user, later);
    // The code just before is still good; it leaves the newer ones for the steps below.
    let on = web.call("/me/two-step/confirm", &one, Some(json!({"code": at(-1).await.unwrap()}))).await;
    assert_eq!(on.0, 200, "{}", on.1);
    let spare = on.1["data"]["codes"][0].as_str().unwrap().to_owned();
    let (_, half) = web.sign_in(me, "brand-new-1").await;
    assert!(half["token"].is_null());
    let ticket = half["two_step"].as_str().unwrap().to_owned();
    assert_eq!(web.call("/me", &ticket, None).await.0, 401, "half signed in opens nothing");
    let code = |t: &str, c: &str| json!({"ticket": t, "code": c});
    assert_eq!(web.call("/auth/login/code", "", Some(code(&ticket, "000"))).await.0, 422);
    let now = at(1).await.unwrap();
    let (st, v) = web.call("/auth/login/code", "", Some(code(&ticket, &now))).await;
    assert_eq!((st, web.call("/me", v["token"].as_str().unwrap_or_default(), None).await.0), (200, 200), "{v}");
    assert_eq!(web.call("/auth/login/code", "", Some(code(&ticket, &now))).await.0, 409, "a sign-in is finished once");
    let again = web.sign_in(me, "brand-new-1").await.1["two_step"].as_str().unwrap().to_owned();
    assert_eq!(web.call("/auth/login/code", "", Some(code(&again, &now))).await.0, 422, "a code works once");
    assert_eq!(web.call("/auth/login/code", "", Some(code(&again, &spare))).await.0, 200, "a kept code");
    let again = web.sign_in(me, "brand-new-1").await.1["two_step"].as_str().unwrap().to_owned();
    for _ in 0..5 {
        assert_eq!(web.call("/auth/login/code", "", Some(code(&again, &spare))).await.0, 422);
    }
    assert_eq!(web.call("/auth/login/code", "", Some(code(&again, &at(1).await.unwrap()))).await.0, 409, "five tries");

    // A lost phone: only an administrator can turn it off for them.
    assert_eq!(web.call(&format!("/admin/staff/{user}/two-step-off"), &doctor, Some(json!({}))).await.0, 403);
    let owner = token(&web.sign_in("owner@demo", demo::PASSWORD).await.1);
    assert_eq!(web.call(&format!("/admin/staff/{user}/two-step-off"), &owner, Some(json!({}))).await.0, 200);
    let still = token(&web.sign_in(me, "brand-new-1").await.1);

    // Forgotten: the same answer for anyone; a link by email that works once and signs everyone out.
    let ask = |e: &str| json!({"clinic": "alshifa", "email": e});
    let nobody = web.call("/auth/forgot", "", Some(ask("nobody@demo"))).await;
    assert_eq!(nobody, web.call("/auth/forgot", "", Some(ask(me))).await);
    let mut letters = vec![];
    for _ in 0..100 {
        letters = mail.sent();
        if !letters.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(letters.len(), 1, "{letters:?}");
    let link = letters[0].split_whitespace().find(|w| w.starts_with("https://clinic.example/reset#")).unwrap();
    let c = link.split_once('#').unwrap().1;
    assert_eq!(web.call("/auth/reset", "", Some(json!({"code": c, "password": "x"}))).await.0, 422);
    assert_eq!(web.call("/auth/reset", "", Some(json!({"code": c, "password": "from-the-mail"}))).await.0, 200);
    assert_eq!(web.call("/auth/reset", "", Some(json!({"code": c, "password": "from-the-mail"}))).await.0, 409);
    assert_eq!(web.call("/me", &still, None).await.0, 401);
    token(&web.sign_in(me, "from-the-mail").await.1);

    // Guessing: after five wrong ones even the right one waits; others are not held up.
    for _ in 0..5 {
        assert_eq!(web.sign_in("nurse@demo", "guess-guess").await.0, 422);
    }
    assert_eq!(web.sign_in("nurse@demo", demo::PASSWORD).await.0, 409);
    assert_eq!(web.sign_in("doctor@demo", demo::PASSWORD).await.0, 200);

    // None of it is copied to clinic PCs, and the log holds no password.
    let logged: Vec<String> = sqlx::query_scalar("SELECT data FROM change_log WHERE table_name = 'users'").fetch_all(db.pool()).await.unwrap();
    assert!(logged.iter().any(|p| p.contains("two_step")) && !logged.iter().any(|p| p.contains("argon2") || p.contains("brand-new")));
    let _ = std::fs::remove_dir_all(dir);
}
