//! Plans with limits, ClinicFlow's own bills, opening a company to help and the data export, through the real routes.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_api::{AppState, router};
use clinicflow_notify::config::Config;
use clinicflow_notify::graph::FakeGraph;
use clinicflow_notify::pay::{FakeGateway, Payments};
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_store::plans::{self, Agreed, Limits};
use clinicflow_store::repo::demo;
use clinicflow_store::{Db, Sealer, Tenants, platform, today};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;

struct Web {
    http: reqwest::Client,
    at: String,
}

impl Web {
    async fn call(&self, token: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}/api{path}", self.at);
        let r = match body {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        let r = r.bearer_auth(token).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn plans_bills_help_export() {
    let dir = std::env::temp_dir().join(format!("cf-plans-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let control = Db::connect(&clinicflow_store::testing::database_url(&dir, "control").await.unwrap(), "test").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control.clone(), Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let t = tenants.create("demo", "Demo", &url, "booking,reception,billing,pharmacy", 2).await.unwrap();
    let db = tenants.db(&t).await.unwrap();
    demo::seed(&db).await.unwrap();
    platform::add_admin(&control, "root@x.in", "Asha", "a-long-password").await.unwrap();

    let gateway = Arc::new(FakeGateway::default());
    let payments = Payments::new(gateway.clone(), tenants.clone(), None).with_own_keys(Some("rzp_test_own".into()), Some("s".into()));
    let app = router(AppState {
        tenants: tenants.clone(),
        whatsapp: WhatsApp::new(Config::fake(), Arc::new(FakeGraph::default()), tenants.clone()),
        payments: payments.clone(),
        abdm: clinicflow_abdm::Abdm::new(Arc::new(clinicflow_abdm::Fake::default()), tenants.clone()),
        max_discount_pct: 20,
        ui_dir: None,
        first_run_setup: false,
        files_dir: dir.join("files"),
        links: Default::default(),
        tickets: Default::default(),
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = Web { http: reqwest::Client::new(), at: format!("http://{}", l.local_addr().unwrap()) };
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let boss =
        web.call("", "/platform/login", Some(json!({"email": "root@x.in", "password": "a-long-password"}))).await.1["token"].as_str().unwrap().to_owned();
    let sign_in = async |email: &str| {
        let v = web.call("", "/auth/login", Some(json!({"clinic": "demo", "email": email, "password": demo::PASSWORD}))).await.1;
        v["token"].as_str().unwrap().to_owned()
    };
    let (owner, desk) = (sign_in("owner@demo").await, sign_in("reception@demo").await);

    // Without a plan nothing is limited.
    let room = async |name: &str| {
        let p = json!({"name": name, "email": format!("{name}@x.in"), "password": "long-enough-1", "roles": [{"role": "nurse", "clinic_id": null}]});
        let clinic: String = sqlx::query_scalar("SELECT id FROM clinics LIMIT 1").fetch_one(db.pool()).await.unwrap();
        let mut p = p;
        p["roles"][0]["clinic_id"] = json!(clinic);
        web.call(&owner, "/admin/staff", Some(p)).await
    };
    assert_eq!(room("one").await.0, 200);
    let list = web.call(&boss, "/platform/plans", None).await.1;
    assert_eq!(list["data"].as_array().unwrap().len(), 5, "{list}");
    assert_eq!(web.call(&owner, "/platform/plans", None).await.0, 401, "clinic staff cannot reach super admin");
    let clinic_plan = list["data"].as_array().unwrap().iter().find(|p| p["name"] == "Clinic").unwrap().clone();

    // Too small for what is in use: refused, with the reason.
    let path = format!("/platform/companies/{}/plan", t.id);
    let mut ask = json!({"plan_id": clinic_plan["id"], "price": 500_000, "modules": ["booking", "reception", "billing"], "limits": {"staff": 2}});
    let (code, v) = web.call(&boss, &path, Some(ask.clone())).await;
    assert!(code == 409 && v["error"]["message"].as_str().unwrap().contains("staff"), "{v}");
    let used = web.call(&owner, "/admin/plan", None).await.1["data"]["usage"]["staff"].as_i64().unwrap();
    ask["limits"] = json!({"staff": used, "patients": 1});
    assert_eq!(web.call(&boss, &path, Some(ask.clone())).await.0, 200);
    let (code, v) = room("two").await;
    assert!(code == 409 && v["error"]["message"].as_str().unwrap().contains("Settings, Plan"), "{v}");
    let p = web.call(&owner, "/admin/plan", None).await.1["data"].clone();
    assert_eq!((p["subscription"]["plan"]["name"].as_str(), p["subscription"]["plan"]["price"].as_i64()), (Some("Clinic"), Some(500_000)));
    assert!(p["modules"].as_array().unwrap().iter().any(|m| m["key"] == "pharmacy" && m["on"] == false), "the plan sets the modules");
    // Past the patients limit the desk still works.
    let (code, v) = web.call(&desk, "/patients", Some(json!({"full_name": "New Person", "phone": "9800011122", "gender": "female"}))).await;
    assert!(code != 409, "{v}");
    // Changing the plan itself changes nothing for the company.
    let mut other = clinic_plan.clone();
    other["price"] = json!(1);
    assert_eq!(web.call(&boss, &format!("/platform/plans/{}", clinic_plan["id"].as_str().unwrap()), Some(other)).await.0, 200);
    assert_eq!(web.call(&owner, "/admin/plan", None).await.1["data"]["subscription"]["plan"]["price"], 500_000);

    // Add-ons: more room at once, a module on, what they cost together, and removed only when the month ends.
    let addon = async |body: Value| web.call(&boss, "/platform/addons", Some(body)).await;
    assert_ne!(addon(json!({"name": "Bad", "price": 1, "gives": "module:nothing", "amount": 1, "is_active": 1})).await.0, 200);
    assert_eq!(addon(json!({"name": "One more login", "price": 20_000, "gives": "staff", "amount": 1, "is_active": 1})).await.0, 200);
    assert_eq!(addon(json!({"name": "Pharmacy", "price": 90_000, "gives": "module:pharmacy", "amount": 1, "is_active": 1})).await.0, 200);
    assert_eq!(web.call(&owner, "/platform/addons", None).await.0, 401);
    let extras = web.call(&owner, "/admin/plan", None).await.1["data"]["extras"].clone();
    assert_eq!(extras.as_array().unwrap().len(), 2, "{extras}");
    let offered = web.call(&boss, "/platform/addons", None).await.1["data"].clone();
    let one = |name: &str| offered.as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()["id"].clone();
    let mine = format!("/platform/companies/{}/addons", t.id);
    for (name, n) in [("One more login", 2), ("Pharmacy", 1)] {
        let (code, v) = web.call(&boss, &mine, Some(json!({"addon_id": one(name), "quantity": n}))).await;
        assert_eq!(code, 200, "{v}");
    }
    assert_eq!(web.call(&boss, &mine, Some(json!({"addon_id": one("Pharmacy"), "quantity": 1}))).await.0, 409);
    assert_eq!(room("two").await.0, 200, "the add-on makes room");
    let p = web.call(&owner, "/admin/plan", None).await.1["data"].clone();
    assert_eq!((p["subscription"]["monthly"].as_i64(), p["subscription"]["limits"]["staff"].as_i64()), (Some(630_000), Some(used + 2)));
    let pharmacy = |p: &Value| p["modules"].as_array().unwrap().iter().any(|m| m["key"] == "pharmacy" && m["on"] == true);
    assert!(pharmacy(&p));
    let row = p["subscription"]["addons"].as_array().unwrap().iter().find(|a| a["name"] == "Pharmacy").unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(web.call(&boss, &format!("{mine}/{row}/remove"), Some(json!({}))).await.0, 200);
    assert!(pharmacy(&web.call(&owner, "/admin/plan", None).await.1["data"]), "paid until the month ends");

    // Backups, the server and its log: super admin only, and readable where they are not set up.
    for path in ["/platform/backups", "/platform/server", "/platform/logs", "/platform/deploy", "/platform/deploy/log?id=../x"] {
        assert_eq!(web.call(&owner, path, None).await.0, 401, "{path}");
        let (code, v) = web.call(&boss, path, None).await;
        assert_eq!(code, 200, "{path} {v}");
    }
    assert_eq!(web.call(&boss, "/platform/logs?day=../../secrets", None).await.1["data"]["lines"], json!([]));
    assert_eq!(web.call(&boss, "/platform/deploy", None).await.1["data"]["set_up"], false);
    assert_ne!(web.call(&boss, "/platform/deploy/start", Some(json!({"version": ""}))).await.0, 200, "nothing to deploy to here");
    assert_eq!(web.call(&owner, "/platform/deploy/start", Some(json!({"version": ""}))).await.0, 401);

    // Months: the free days are not billed, then one bill a month, however often it runs.
    let sub = plans::of(&control, &t).await.unwrap();
    let end = sub.period_end.clone().unwrap();
    assert_eq!(sub.trial_until, sub.period_end);
    assert_eq!(plans::roll(&tenants, &today()).await.unwrap(), 0);
    assert_eq!(plans::roll(&tenants, &end).await.unwrap(), 1);
    assert!(plans::bills(&control, None).await.unwrap().is_empty(), "free days");
    assert!(!pharmacy(&web.call(&owner, "/admin/plan", None).await.1["data"]), "the add-on ended with the month");
    let month = plans::next_month(&end);
    let next = Agreed {
        plan_id: clinic_plan["id"].as_str().unwrap().into(),
        name: String::new(),
        price: 700_000,
        modules: "booking,reception".into(),
        limits: Limits { staff: Some(1), ..Default::default() },
    };
    plans::put_on(&tenants, &t.id, &next, true, "x").await.unwrap();
    assert_eq!(plans::roll(&tenants, &month).await.unwrap(), 1);
    assert_eq!(plans::roll(&tenants, &month).await.unwrap(), 0);
    let bills = plans::bills(&control, Some(&t.id)).await.unwrap();
    assert_eq!((bills.len(), bills[0].amount, bills[0].period_start.as_str()), (1, 540_000, end.as_str()));
    assert!(plans::of(&control, &t).await.unwrap().next.is_some(), "too much in use: it waits");

    // Paying it: one link while it lasts, written down once; by hand it is closed once.
    let link = payments.company_link(&bills[0].id).await.unwrap();
    assert_eq!(payments.company_link(&bills[0].id).await.unwrap(), link);
    let made = plans::bill_by_id(&control, &bills[0].id).await.unwrap().link_id.unwrap();
    gateway.pay(&made, 540_000);
    payments.check_company_bills(None).await.unwrap();
    let b = plans::bill_by_id(&control, &bills[0].id).await.unwrap();
    assert_eq!((b.status.as_str(), b.reference), ("paid", Some(format!("pay_{made}"))));
    assert_eq!(web.call(&boss, &format!("/platform/bills/{}/paid", b.id), Some(json!({"reference": "cash"}))).await.0, 409);
    assert!(payments.company_link(&b.id).await.is_err());

    // Helping: a reason, once, looking only; the company sees who and why.
    let who: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'owner@demo'").fetch_one(db.pool()).await.unwrap();
    let path = format!("/platform/companies/{}/help", t.id);
    assert_ne!(web.call(&boss, &path, Some(json!({"user_id": who, "reason": ""}))).await.0, 200);
    let help = async |change: bool| {
        let v = web.call(&boss, &path, Some(json!({"user_id": who, "reason": "Stock report question", "change": change}))).await.1;
        let code = v["data"]["code"].as_str().unwrap().to_owned();
        let v = web.call("", "/auth/help", Some(json!({"code": code}))).await.1;
        assert_ne!(web.call("", "/auth/help", Some(json!({"code": code}))).await.0, 200, "once");
        v["token"].as_str().unwrap().to_owned()
    };
    let service = json!({"name": "Helper made this", "category": "", "price": 100, "tax_rate": 0});
    let look = help(false).await;
    assert_eq!(web.call(&look, "/admin/prices", None).await.0, 200);
    assert_eq!(web.call(&look, "/admin/prices", Some(service.clone())).await.0, 403);
    assert_eq!(web.call(&look, "/auth/logout", Some(json!({}))).await.0, 200);
    assert_eq!(web.call(&look, "/admin/prices", None).await.0, 401);
    let change = help(true).await;
    let (code, v) = web.call(&change, "/admin/prices", Some(service)).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(web.call(&change, "/me/password", Some(json!({"old": demo::PASSWORD, "new": "taken-over-1"}))).await.0, 403);
    let log = web.call(&owner, "/admin/activity", None).await.1["data"]["entries"].to_string();
    assert!(log.contains("ClinicFlow team (Asha)") && log.contains("Stock report question") && log.contains("Helper made this"), "{log}");

    // The export: company administrators only, one download, everything readable.
    assert_eq!(web.call(&desk, "/admin/export", None).await.0, 403);
    let sets = web.call(&owner, "/admin/export", None).await.1["data"].clone();
    let keys: Vec<&str> = sets.as_array().unwrap().iter().map(|s| s["key"].as_str().unwrap()).collect();
    assert!(keys.contains(&"patients") && !keys.contains(&"pharmacy"), "only what the plan has: {keys:?}");
    let all: Vec<&str> = clinicflow_store::repo::export::SETS.iter().map(|s| s.key).collect();
    let v = web.call(&owner, "/admin/export", Some(json!({"sets": all}))).await.1;
    let at = format!("{}{}", web.at, v["data"]["url"].as_str().unwrap_or_else(|| panic!("{v}")));
    let got = web.http.get(&at).send().await.unwrap();
    assert_eq!(got.headers()["content-type"], "application/zip");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(got.bytes().await.unwrap().to_vec())).unwrap();
    assert_eq!(web.http.get(&at).send().await.unwrap().status(), 404, "one download");
    let mut read = |name: &str| {
        let mut s = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    let patients: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM patients WHERE deleted_at IS NULL").fetch_one(db.pool()).await.unwrap();
    let text = read("patients.csv");
    assert!(text.starts_with("\u{feff}mrn,name,"));
    assert_eq!(text.lines().count() as i64, patients + 1);
    assert!(read("bills.csv").contains("PMN/INV/"));
    assert!(!read("staff_roles.csv").contains("argon2"));
    assert!(read("prices.csv").contains("Helper made this"));
    let _ = std::fs::remove_dir_all(dir);
}
