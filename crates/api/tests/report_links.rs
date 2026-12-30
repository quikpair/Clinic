//! Sharing a lab report with a private link, over the real routes. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_store::repo::demo;
use clinicflow_store::repo::lab::{self, ResultIn};
use common::Web;
use serde_json::json;

#[tokio::test]
async fn a_link_for_the_patient() {
    let w = Web::start("share", "reception,billing,laboratory").await;
    let (head, desk) = (w.sign_in("labhead@demo", demo::PASSWORD).await, w.sign_in("accounts@demo", demo::PASSWORD).await);
    let patient: String = sqlx::query_scalar("SELECT id FROM patients ORDER BY mrn LIMIT 1").fetch_one(w.db.pool()).await.unwrap();
    let test = lab::catalog(&w.db).await.unwrap().into_iter().find(|t| t.code == "NS1").unwrap().id;
    let made = w.data(&head, "/lab/orders", Some(json!({"patient_id": patient, "tests": [test], "payment": {"method": "cash"}}))).await;
    let id = made["order_id"].as_str().unwrap().to_owned();
    let share = format!("/lab/orders/{id}/share");
    assert_eq!(w.call(&head, &share, Some(json!({}))).await.0, 409, "no report yet");

    lab::collect(&w.db, &id, Some("u1")).await.unwrap();
    let row = lab::order(&w.db, &id).await.unwrap().rows.remove(0);
    let value = ResultIn { item_id: row.item_id, test_id: row.test_id, value: "positive".into(), comment: None };
    lab::save_results(&w.db, &id, &[value], Some("u1")).await.unwrap();
    lab::verify(&w.db, &id, "u2").await.unwrap();
    lab::release(&w.db, &id, None, Some("u2")).await.unwrap();

    assert_eq!(w.call("", &share, Some(json!({}))).await.0, 401);
    assert_eq!(w.call(&desk, &share, Some(json!({}))).await.0, 403, "only people who may read lab work");
    let link = w.data(&head, &share, Some(json!({}))).await;
    let (page, code) = link["url"].as_str().unwrap().split_once('#').unwrap();
    assert!(page.ends_with("/r/demo"), "{page}");
    assert_eq!(w.data(&head, &share, None).await["working"], 1);

    let open = async |slug: &str, code: &str| w.call("", &format!("/shared-reports/{slug}"), Some(json!({"code": code}))).await;
    let (st, v) = open("demo", code).await;
    assert_eq!((st, v["data"]["clinic"].as_str()), (200, Some("Demo")), "{v}");
    assert!(v["data"]["report"]["rows"].to_string().to_lowercase().contains("positive"), "{v}");
    for (slug, code) in [("demo", "wrong"), ("demo", ""), ("nobody", code)] {
        assert_eq!(open(slug, code).await.0, 404);
    }
    let who: i64 =
        sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM patient_access_log WHERE detail LIKE '%shared link%' OR detail LIKE 'Made a link%'")
            .fetch_one(w.db.pool())
            .await
            .unwrap();
    assert_eq!(who, 2, "making and opening it are both in Who opened");

    let stop = async |token: &str| w.http.delete(format!("{}/api{share}", w.at)).bearer_auth(token).send().await.unwrap().status().as_u16();
    assert_eq!((stop("").await, stop(&desk).await, stop(&head).await), (401, 403, 200));
    assert_eq!(open("demo", code).await.0, 404);
}
