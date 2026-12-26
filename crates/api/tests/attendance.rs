//! Attendance through the real routes: the module switch on every one, who may see everyone's, and a day from check in
//! to the manager's answer. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_store::repo::demo;
use clinicflow_store::today;
use common::Web;
use serde_json::{Value, json};

fn here(what: &str) -> Value {
    json!({"what": what, "lat": 11.2588, "lng": 75.7804, "accuracy": 10.0, "age_s": 0, "device": "p1"})
}

#[tokio::test]
async fn check_in_and_who_may_look() {
    let w = Web::start("attendance", "reception,hrm").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let nurse = w.sign_in("nurse@demo", demo::PASSWORD).await;
    let boss = w.sign_in("admin@demo", demo::PASSWORD).await;
    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics LIMIT 1").fetch_one(w.db.pool()).await.unwrap();

    // The place: not on without one, not by a nurse.
    let path = format!("/admin/clinics/{clinic}/attendance-place");
    assert_eq!(w.call(&owner, &path, Some(json!({"on": true, "radius_m": 100}))).await.0, 422);
    let good = json!({"on": true, "lat": 11.2588, "lng": 75.7804, "radius_m": 100});
    assert_eq!(w.call(&nurse, &path, Some(good.clone())).await.0, 403);
    assert_eq!(w.data(&boss, &path, Some(good.clone())).await, good);

    // In; the owner sees it, the nurse does not see others.
    assert_eq!(w.data(&nurse, "/attendance", None).await["open"], Value::Null);
    let far = json!({"what": "in", "lat": 11.27, "lng": 75.7804, "accuracy": 10.0, "age_s": 0});
    assert_eq!(w.data(&nurse, "/attendance/press", Some(far)).await["why"], "outside");
    assert_eq!(w.data(&nurse, "/attendance/press", Some(here("in"))).await["ok"], true);
    assert_eq!(w.call(&nurse, "/attendance/press", Some(here("in"))).await.0, 409);
    let open = w.data(&nurse, "/attendance", None).await["open"].clone();
    assert_eq!((open["clinic"].as_str(), open["ended"].as_bool()), (Some("Al Shifa Clinic"), Some(false)));
    for p in ["today", "waiting", "month", "shifts"] {
        assert_eq!(w.call(&nurse, &format!("/staff-attendance/{p}"), None).await.0, 403, "{p}");
        assert_eq!(w.call(&owner, &format!("/staff-attendance/{p}"), None).await.0, 200, "{p}");
    }
    let board = w.data(&boss, "/staff-attendance/today", None).await;
    let me = board["people"].as_array().unwrap().iter().find(|p| p["name"] == "Nisha").unwrap().clone();
    assert_eq!((me["state"].as_str(), me["session"].as_str()), (Some("in"), open["id"].as_str()));

    // Signing out never checks out; the manager can.
    w.call(&nurse, "/auth/logout", Some(json!({}))).await;
    let out = format!("/staff-attendance/sessions/{}/check-out", open["id"].as_str().unwrap());
    assert_eq!(w.call(&boss, &out, Some(json!({}))).await.0, 422, "without a reason");
    w.data(&boss, &out, Some(json!({"reason": "Went home"}))).await;
    let id = me["id"].as_str().unwrap();
    let page = w.data(&owner, &format!("/staff-attendance/people/{id}/days/{}", today()), None).await;
    assert_eq!(page["info"]["sessions"][0]["closed_by"], "manager");
    assert!(!page.to_string().contains("75.78") && !page.to_string().contains("lat_e7"), "managers see the distance only");

    // Shifts and rules.
    let shift = w.data(&boss, "/staff-attendance/shifts", Some(json!({"name": "Day", "parts": [{"start": 540, "end": 1020}]}))).await["id"].clone();
    w.data(&boss, &format!("/staff-attendance/people/{id}/shift"), Some(json!({"shift_id": shift, "off_days": "7", "checks_in": true}))).await;
    assert_eq!(w.data(&owner, "/staff-attendance/shifts", None).await["shifts"][0]["people"], 1);
    let mut rules = w.data(&owner, "/admin/attendance-rules", None).await;
    rules["late_after_min"] = json!(5);
    assert_eq!(w.data(&owner, "/admin/attendance-rules", Some(rules)).await["late_after_min"], 5);
}

#[tokio::test]
async fn off_when_the_module_is_off() {
    let w = Web::start("attendance-off", "reception").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let gets = ["/attendance", "/attendance/days/2026-12-01", "/staff-attendance/today", "/staff-attendance/waiting", "/staff-attendance/month"];
    let more = ["/staff-attendance/shifts", "/staff-attendance/people/x/days/2026-12-01", "/admin/attendance-rules", "/admin/clinics/x/attendance-place"];
    for p in gets.iter().chain(&more) {
        assert_eq!(w.call(&owner, p, None).await.0, 403, "{p}");
    }
    for (p, body) in [
        ("/attendance/press", here("in")),
        ("/attendance/correction", json!({"session": "x", "left_at": "18:00", "reason": "x"})),
        ("/staff-attendance/sessions/x/decide", json!({"left_at": "18:00"})),
        ("/staff-attendance/sessions/x/check-out", json!({"reason": "x"})),
        ("/staff-attendance/add", json!({"user_id": "x"})),
        ("/staff-attendance/shifts", json!({"name": "x"})),
        ("/staff-attendance/shifts/x/remove", json!({})),
        ("/staff-attendance/people/x/shift", json!({"checks_in": true})),
        ("/admin/attendance-rules", json!({})),
        ("/admin/clinics/x/attendance-place", json!({"on": false, "radius_m": 100})),
    ] {
        assert_eq!(w.call(&owner, p, Some(body)).await.0, 403, "{p}");
    }
}
