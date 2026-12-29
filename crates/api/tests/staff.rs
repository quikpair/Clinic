//! Leave, the roster, staff records, salary and expenses through the real routes: the module switch and who may see
//! what. The sums are tested in the store. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_domain::booking::add_days;
use clinicflow_store::repo::demo;
use clinicflow_store::today;
use common::Web;
use serde_json::{Value, json};

#[tokio::test]
async fn leave_and_the_roster() {
    let w = Web::start("staffleave", "reception,hrm").await;
    let (boss, nurse) = (w.sign_in("admin@demo", demo::PASSWORD).await, w.sign_in("nurse@demo", demo::PASSWORD).await);
    for p in ["/staff-people", "/staff-leave", "/staff-leave/waiting", "/staff-leave/types", "/staff-leave/holidays", "/staff-roster?from=2026-12-07"] {
        assert_eq!(w.call(&nurse, p, None).await.0, 403, "{p}");
        assert_eq!(w.call(&boss, p, None).await.0, 200, "{p}");
    }
    let day = today();
    let ask = json!({"type_id": "casual", "from_day": day, "reason": "Family"});
    let id = w.data(&nurse, "/my/leave", Some(ask.clone())).await["id"].as_str().unwrap().to_owned();
    assert_eq!(w.call(&nurse, "/my/leave", Some(ask)).await.0, 409);
    assert_eq!(w.data(&boss, "/staff-leave/waiting", None).await, 1);
    let answer = format!("/staff-leave/{id}/decide");
    assert_eq!(w.call(&nurse, &answer, Some(json!({"yes": true}))).await.0, 403);
    w.data(&boss, &answer, Some(json!({"yes": true}))).await;
    let mine = w.data(&nurse, "/my/leave", None).await;
    assert_eq!((mine["requests"][0]["status"].as_str(), mine["balances"][0]["left"].as_str()), (Some("approved"), Some("11")));
    // Someone else's cannot be taken back.
    let pharmacy = w.sign_in("pharmacy@demo", demo::PASSWORD).await;
    assert_eq!(w.call(&pharmacy, &format!("/my/leave/{id}/cancel"), Some(json!({}))).await.0, 404);

    let who = w.data(&boss, "/staff-people", None).await.as_array().unwrap().iter().find(|p| p["name"] == "Nisha").unwrap()["id"].clone();
    w.data(&boss, "/staff-roster", Some(json!({"user_id": who, "day": day, "what": "off"}))).await;
    assert_eq!(w.call(&nurse, "/staff-roster", Some(json!({"user_id": who, "day": day, "what": "usual"}))).await.0, 403);
}

#[tokio::test]
async fn records_and_salary() {
    let w = Web::start("staffpay", "reception,hrm").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let (boss, nurse) = (w.sign_in("admin@demo", demo::PASSWORD).await, w.sign_in("nurse@demo", demo::PASSWORD).await);
    let people = w.data(&owner, "/salary/people", None).await;
    let who = people.as_array().unwrap().iter().find(|p| p["name"] == "Nisha").unwrap()["id"].as_str().unwrap().to_owned();
    let record = format!("/staff-records/{who}");
    let bank = json!({"designation": "Nurse", "bank": {"holder": "Nisha", "bank": "HDFC Bank", "account": "50100123454321", "ifsc": "HDFC0001234"}});
    w.data(&boss, &record, Some(bank)).await;
    assert!(!w.data(&boss, &record, None).await.to_string().contains("50100123454321"));
    // The full number only for who pays salaries: a clinic admin does not.
    assert_eq!(w.call(&boss, &format!("{record}/bank"), None).await.0, 403);
    assert_eq!(w.data(&owner, &format!("{record}/bank"), None).await["account"], "50100123454321");
    for t in [&boss, &nurse] {
        for p in ["/salary", "/salary/people", "/salary/accounts"] {
            assert_eq!(w.call(t, p, None).await.0, 403, "{p}");
        }
    }
    assert_eq!(w.call(&nurse, &record, None).await.0, 403);

    // The month before: nobody checks in at the demo clinic, so it is a full month.
    let month = add_days(&format!("{}-01", &today()[..7]), -1).unwrap()[..7].to_owned();
    let pay = json!({"from_month": month, "pay": {"per": "month", "amount": 2_500_000}});
    assert_eq!(w.call(&boss, &format!("/salary/people/{who}/pay"), Some(pay.clone())).await.0, 403);
    w.data(&owner, &format!("/salary/people/{who}/pay"), Some(pay)).await;
    let run = w.data(&owner, "/salary", Some(json!({"month": month}))).await["id"].as_str().unwrap().to_owned();
    let page = w.data(&owner, &format!("/salary/{run}"), None).await;
    assert_eq!((page["total"].as_i64(), page["problems"].as_array().unwrap().len()), (Some(2_500_000), 0), "{page}");
    w.data(&owner, &format!("/salary/{run}/approve"), Some(json!({"total": 2_500_000}))).await;
    assert_eq!(w.data(&nurse, "/my/slips", None).await, json!([]), "not before it is paid");
    w.data(&owner, &format!("/salary/{run}/pay"), Some(json!({"account": "bank", "day": today()}))).await;
    assert_eq!(w.data(&nurse, "/my/slips", None).await[0]["net"], 2_500_000);
    let link = w.data(&nurse, &format!("/my/slips/{run}"), None).await["url"].as_str().unwrap().to_owned();
    let url = if link.starts_with("/api") { format!("{}{link}", w.at) } else { format!("{}/api{link}", w.at) };
    assert!(w.http.get(url).send().await.unwrap().bytes().await.unwrap().starts_with(b"%PDF"));
    let pharmacy = w.sign_in("pharmacy@demo", demo::PASSWORD).await;
    assert_eq!(w.call(&pharmacy, &format!("/my/slips/{run}"), None).await.0, 404);
}

#[tokio::test]
async fn expenses() {
    let w = Web::start("expenseweb", "reception,expenses").await;
    let (owner, nurse) = (w.sign_in("owner@demo", demo::PASSWORD).await, w.sign_in("nurse@demo", demo::PASSWORD).await);
    assert_eq!(w.call(&nurse, "/expenses/setup", None).await.0, 403);
    let s = w.data(&owner, "/expenses/setup", None).await;
    let bill = json!({"clinic_id": s["clinics"][0]["id"], "category": s["categories"][0], "amount": 120_000, "paid_to": "KSEB", "due_day": today()});
    assert_eq!(w.call(&nurse, "/expenses", Some(bill.clone())).await.0, 403);
    w.data(&owner, "/expenses", Some(bill)).await;
    let url = format!("/expenses?from={0}&to={0}", today());
    let b = w.data(&owner, &url, None).await;
    assert_eq!((b["to_pay"].as_i64(), b["spent"].as_i64()), (Some(120_000), Some(0)));
}

#[tokio::test]
async fn off_when_the_plan_does_not_have_them() {
    let w = Web::start("staffoff", "reception").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    for p in [
        "/my/leave",
        "/my/slips",
        "/staff-people",
        "/staff-leave",
        "/staff-leave/types",
        "/staff-leave/holidays",
        "/staff-records/x",
        "/salary",
        "/salary/people",
        "/salary/x",
        "/expenses/setup",
    ] {
        let (code, v): (u16, Value) = w.call(&owner, p, None).await;
        assert_eq!(code, 403, "{p}: {v}");
    }
}
