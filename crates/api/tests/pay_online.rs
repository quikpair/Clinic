//! Port step 9h: paying online against a small stand-in for Razorpay's API, through the real client, webhook route and
//! billing. SQLite, or Postgres with CF_TEST_POSTGRES.

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::{Json, Router};
use clinicflow_api::{AppState, router};
use clinicflow_notify::config::Config;
use clinicflow_notify::graph::FakeGraph;
use clinicflow_notify::pay::{Payments, Razorpay};
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_store::repo::{billing, demo, pay_online as po};
use clinicflow_store::{Db, Sealer, Tenants};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// id → (what was asked, status)
type Links = Arc<Mutex<HashMap<String, (Value, &'static str)>>>;

async fn razorpay(State(links): State<Links>, m: Method, uri: Uri, h: HeaderMap, body: String) -> (StatusCode, Json<Value>) {
    // rzp_test_abc:s3cret
    if h.get("authorization").is_none_or(|v| v != "Basic cnpwX3Rlc3RfYWJjOnMzY3JldA==") {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"description": "Authentication failed"}})));
    }
    let mut l = links.lock().unwrap();
    let path = uri.path().trim_start_matches("/v1/").to_owned();
    let parts: Vec<&str> = path.split('/').collect();
    let v = match (m.as_str(), parts.as_slice()) {
        ("GET", ["payments"]) => json!({"items": []}),
        ("POST", ["payment_links"] | ["payments", "qr_codes"]) => {
            let id = format!("x_{}", l.len() + 1);
            l.insert(id.clone(), (serde_json::from_str(&body).unwrap(), "created"));
            json!({"id": id, "short_url": format!("https://rzp.example/{id}"), "image_url": format!("https://rzp.example/{id}.png")})
        }
        ("GET", ["payment_links", id]) => {
            let (ask, status) = &l[*id];
            let paid = *status == "paid";
            let list = if paid { json!([{"payment_id": format!("pay_{id}"), "amount": ask["amount"], "status": "captured"}]) } else { Value::Null };
            json!({"id": id, "status": status, "payments": list})
        }
        ("GET", ["payments", "qr_codes", id, "payments"]) => match &l[*id] {
            (ask, "paid") => json!({"items": [{"id": format!("pay_{id}"), "amount": ask["payment_amount"], "status": "captured"}]}),
            _ => json!({"items": []}),
        },
        ("GET", ["payments", "qr_codes", id]) => json!({"id": id, "status": "active"}),
        ("POST", ["payment_links", id, "cancel"]) => {
            l.get_mut(*id).unwrap().1 = "cancelled";
            json!({"id": id})
        }
        _ => return (StatusCode::NOT_FOUND, Json(json!({"error": {"description": "no such thing"}}))),
    };
    (StatusCode::OK, Json(v))
}

async fn serve(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    at
}

async fn n(db: &Db, sql: &str) -> i64 {
    sqlx::query_scalar(&db.sql(sql)).fetch_one(db.pool()).await.unwrap()
}

/// A bill nobody has paid: (id, amount due).
async fn bill(db: &Db, at: usize) -> (String, i64) {
    let c = billing::ready_to_bill(db, None).await.unwrap().remove(at);
    let user: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'reception@demo'").fetch_one(db.pool()).await.unwrap();
    let b = billing::CounterBill {
        patient_id: c.patient_id.clone(),
        encounter_id: Some(c.encounter_id.clone()),
        invoice_id: Some(c.invoice_id.clone()),
        charges: c.items.iter().map(|i| billing::ChargeQty { id: i.id.clone(), quantity: i.quantity }).collect(),
        extra: vec![],
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: None,
        collect_dues: false,
    };
    let mut tx = db.begin().await.unwrap();
    let out = billing::counter_bill(&mut tx, &b, &user, None, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    (out.invoice_id, out.total)
}

#[tokio::test]
async fn paying_online() {
    let dir = std::env::temp_dir().join(format!("cf-pay-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&dir, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,reception,billing,patient_portal", 1).await.unwrap();
    let t = tenants.by_slug("alshifa").await.unwrap();
    let db = tenants.db(&t).await.unwrap();
    demo::seed(&db).await.unwrap();
    let links = Links::default();
    let rzp = serve(Router::new().fallback(razorpay).with_state(links.clone())).await;
    let pay = Payments::new(Arc::new(Razorpay::new(&format!("{rzp}/v1"))), tenants.clone(), Some("https://clinic.example/".into()));
    let api = serve(router(AppState {
        whatsapp: WhatsApp::new(Config::fake(), Arc::new(FakeGraph::default()), tenants.clone()),
        payments: pay.clone(),
        abdm: clinicflow_abdm::Abdm::new(Arc::new(clinicflow_abdm::Fake::default()), tenants.clone()),
        tenants: tenants.clone(),
        max_discount_pct: 20,
        ui_dir: None,
        first_run_setup: false,
        files_dir: dir.join("files"),
        links: Default::default(),
        tickets: Default::default(),
    }))
    .await;

    // Keys: checked with Razorpay before they are kept, sealed.
    let (one, due) = bill(&db, 0).await;
    assert!(pay.request(&t, &db, std::slice::from_ref(&one), "link", None).await.is_err(), "not set up");
    assert!(pay.connect(&db, "abc", "s3cret").await.is_err());
    assert!(pay.connect(&db, "rzp_test_abc", "wrong").await.is_err());
    assert!(!pay.ready(&t, &db).await.unwrap());
    pay.connect(&db, "rzp_test_abc", "s3cret").await.unwrap();
    pay.connect(&db, "rzp_test_abc", "").await.unwrap();
    assert!(!po::account(&db).await.unwrap().unwrap().secret_sealed.contains("s3cret"));

    // A link: asked twice, made once. Not paid yet: nothing changes.
    let r = pay.request(&t, &db, std::slice::from_ref(&one), "link", Some("u1")).await.unwrap();
    assert_eq!(pay.request(&t, &db, std::slice::from_ref(&one), "link", Some("u1")).await.unwrap().id, r.id);
    let ext = r.external_id.clone().unwrap();
    {
        let l = links.lock().unwrap();
        assert_eq!((l.len(), &l[&ext].0["amount"], &l[&ext].0["callback_url"]), (1, &json!(due), &json!("https://clinic.example/p/alshifa")));
    }
    pay.check(&db, &r).await.unwrap();
    let before = n(&db, "SELECT CAST(COUNT(*) AS BIGINT) FROM payments").await;

    // The webhook: only with the right signature; the same event twice, and a check at the same time, write one payment.
    let secret = pay.webhook_secret(&db).await.unwrap();
    let event =
        json!({"event": "payment_link.paid", "payload": {"payment_link": {"entity": {"id": ext}}, "payment": {"entity": {"id": "pay_1", "amount": due}}}})
            .to_string();
    let sign = |secret: &str| {
        let tag = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes()), event.as_bytes());
        tag.as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let http = reqwest::Client::new();
    let hook = async |slug: &str, sig: String| {
        http.post(format!("{api}/webhooks/payments/razorpay/{slug}"))
            .header("x-razorpay-signature", sig)
            .body(event.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(hook("alshifa", sign("other")).await, 401);
    assert_eq!(hook("alshifa", String::new()).await, 401);
    assert_eq!(hook("nobody", sign(&secret)).await, 401);
    assert_eq!(n(&db, "SELECT CAST(COUNT(*) AS BIGINT) FROM payments").await, before);
    links.lock().unwrap().get_mut(&ext).unwrap().1 = "paid";
    let (a, b) = tokio::join!(hook("alshifa", sign(&secret)), hook("alshifa", sign(&secret)));
    assert!(a == 200 || b == 200, "{a} {b}");
    assert_eq!(hook("alshifa", sign(&secret)).await, 200);
    pay.sweep().await.unwrap();
    assert_eq!(n(&db, "SELECT CAST(COUNT(*) AS BIGINT) FROM payments").await, before + 1);
    let (status, balance): (String, i64) =
        sqlx::query_as(&db.sql("SELECT status, balance FROM invoices WHERE id = ?")).bind(&one).fetch_one(db.pool()).await.unwrap();
    assert_eq!((status.as_str(), balance), ("paid", 0));
    let done = po::get(&db, &r.id).await.unwrap();
    assert_eq!((done.status.as_str(), done.excess, done.receipt_no.is_some()), ("paid", 0, true));
    assert_eq!(
        n(&db, "SELECT CAST(COUNT(*) AS BIGINT) FROM payments WHERE method_code = 'online' AND collected_by_user_id IS NULL AND reference = 'pay_1'").await,
        1
    );

    // A UPI QR, heard of by asking alone.
    let (two, due) = bill(&db, 0).await;
    let q = pay.request(&t, &db, std::slice::from_ref(&two), "upi_qr", Some("u1")).await.unwrap();
    assert!(q.image_url.is_some() && q.url.is_none());
    // Paid by a link as well: the second money is too much, and staff are told.
    let l = pay.request(&t, &db, std::slice::from_ref(&two), "link", None).await.unwrap();
    for r in [&q, &l] {
        links.lock().unwrap().get_mut(r.external_id.as_ref().unwrap()).unwrap().1 = "paid";
    }
    sqlx::query("UPDATE payment_requests SET checked_at = 0 WHERE status = 'created'").execute(db.pool()).await.unwrap();
    pay.sweep().await.unwrap();
    let (q, l) = (po::get(&db, &q.id).await.unwrap(), po::get(&db, &l.id).await.unwrap());
    assert_eq!((q.status.as_str(), l.status.as_str(), q.excess + l.excess), ("paid", "paid", due));
    assert_eq!(n(&db, "SELECT CAST(COUNT(*) AS BIGINT) FROM payments").await, before + 2);

    // Settled at the counter: the link is cancelled at Razorpay. Keys cannot be forgotten while one is open.
    let (three, due) = bill(&db, 0).await;
    let r = pay.request(&t, &db, std::slice::from_ref(&three), "link", Some("u1")).await.unwrap();
    assert!(po::forget_account(&db).await.is_err());
    sqlx::query(&db.sql("UPDATE invoices SET balance = 0, amount_paid = ?, status = 'paid' WHERE id = ?"))
        .bind(due)
        .bind(&three)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE payment_requests SET checked_at = 0 WHERE status = 'created'").execute(db.pool()).await.unwrap();
    pay.sweep().await.unwrap();
    assert_eq!(po::get(&db, &r.id).await.unwrap().status, "cancelled");
    assert_eq!(links.lock().unwrap()[r.external_id.as_ref().unwrap()].1, "cancelled");
    assert!(pay.request(&t, &db, &[three], "link", None).await.is_err(), "nothing due");
    // Only the demo may pretend.
    assert!(pay.pretend(&db, &r).await.is_err());
    po::forget_account(&db).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}
