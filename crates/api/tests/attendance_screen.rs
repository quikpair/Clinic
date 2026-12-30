//! The attendance screen at the desk, over the real routes. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_store::repo::demo;
use common::Web;
use serde_json::{Value, json};

async fn screen(w: &Web, key: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let url = format!("{}/api{path}", w.at);
    let r = match body {
        Some(b) => w.http.post(url).json(&b),
        None => w.http.get(url),
    };
    let r = r.header("x-device-key", key).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

/// A clinic with Staff only, no reception: the screen still pairs and works.
#[tokio::test]
async fn a_name_and_a_pin() {
    let w = Web::start("att-screen", "hrm").await;
    let (owner, nurse) = (w.sign_in("owner@demo", demo::PASSWORD).await, w.sign_in("nurse@demo", demo::PASSWORD).await);
    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY id LIMIT 1").fetch_one(w.db.pool()).await.unwrap();

    let add = |kind: &str| json!({"clinic_id": clinic, "type": kind, "name": "Desk"});
    assert_eq!(w.call(&nurse, "/devices", Some(add("attendance"))).await.0, 403);
    assert_eq!(w.call(&owner, "/devices", Some(add("tv"))).await.0, 403, "a TV needs reception");
    let (_, made) = w.call(&owner, "/devices", Some(add("attendance"))).await;
    let code = made["code"].as_str().unwrap_or_else(|| panic!("{made}"));
    let (st, paired) = w.call("", "/devices/pair", Some(json!({"company": "demo", "code": code}))).await;
    assert_eq!(st, 200, "{paired}");
    let key = paired["key"].as_str().unwrap().to_owned();
    assert_eq!(screen(&w, "demo.wrong", "/device/attendance", None).await.0, 401);
    assert_eq!(screen(&w, &key, "/device/tv", None).await.0, 401, "it is not a TV");

    let new = json!({"name": "Leela", "email": "", "never_signs_in": true, "roles": [{"role": "support_staff", "clinic_id": clinic}]});
    let leela = w.data(&owner, "/admin/staff", Some(new)).await["id"].as_str().unwrap().to_owned();
    let pin_path = format!("/staff-attendance/people/{leela}/pin");
    assert_eq!(w.call(&nurse, &pin_path, Some(json!({}))).await.0, 403, "a manager gives the PIN");
    let pin = w.data(&owner, &pin_path, Some(json!({}))).await["pin"].as_str().unwrap().to_owned();

    assert_eq!(screen(&w, &key, "/device/attendance", None).await.0, 422, "attendance is not turned on yet");
    let place = json!({"on": true, "lat": 11.0, "lng": 76.0, "radius_m": 100});
    w.data(&owner, &format!("/admin/clinics/{clinic}/attendance-place"), Some(place)).await;
    let press = |pin: &str, what: &str| json!({"user_id": leela, "pin": pin, "what": what});
    let (st, v) = screen(&w, &key, "/device/attendance", None).await;
    assert_eq!((st, v["people"][0]["name"].as_str()), (200, Some("Leela")), "{v}");
    assert!(!v.to_string().contains("pin"), "nothing about PINs leaves the server: {v}");
    let wrong = if pin == "9876" { "9875" } else { "9876" };
    assert_eq!(screen(&w, &key, "/device/attendance/press", Some(press(wrong, "in"))).await.0, 422);
    assert_eq!(screen(&w, "demo.wrong", "/device/attendance/press", Some(press(&pin, "in"))).await.0, 401);
    assert_eq!(screen(&w, &key, "/device/attendance/press", Some(press(&pin, "in"))).await.0, 200);
    assert!(screen(&w, &key, "/device/attendance", None).await.1["people"][0]["since"].is_i64());
}
