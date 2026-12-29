//! Every report over the real routes, for every role: the server lets in exactly who the list says, and answers.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_domain::report::REPORTS;
use clinicflow_domain::roles::{Role, effective};
use clinicflow_store::repo::demo;
use clinicflow_store::today;
use common::Web;

const MODULES: &str = "reception,booking,billing,pharmacy,laboratory,radiology,whatsapp,hrm";

#[tokio::test]
async fn who_may_open_which() {
    let w = Web::start("reports", MODULES).await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let day = today();
    let path =
        |key: &str| if key == "summary" { format!("/reports/summary?from={day}&to={day}") } else { format!("/reports/tables/{key}?from={day}&to={day}") };
    for r in REPORTS {
        let (code, v) = w.call(&owner, &path(r.key), None).await;
        assert_eq!(code, 200, "{}: {v}", r.key);
    }
    assert_eq!(w.call(&owner, &path("salaries"), None).await.0, 404);

    let staff: Vec<(String, String)> = sqlx::query_as(
        "SELECT u.email, r.key FROM users u JOIN user_roles x ON x.user_id = u.id JOIN roles r ON r.id = x.role_id WHERE x.deleted_at IS NULL ORDER BY u.email",
    )
    .fetch_all(w.db.pool())
    .await
    .unwrap();
    assert!(staff.len() > 8);
    for (email, role) in staff {
        let Some(role) = Role::ALL.into_iter().find(|r| r.as_str() == role) else { panic!("{role}") };
        let may = effective(role, &[]);
        let token = w.sign_in(&email, demo::PASSWORD).await;
        let mut any = false;
        for r in REPORTS {
            let allowed = r.allowed(|p| may.contains(&p));
            any |= allowed;
            let code = w.call(&token, &path(r.key), None).await.0;
            assert_eq!(code, if allowed { 200 } else { 403 }, "{role:?} {}", r.key);
        }
        assert_eq!(w.call(&token, "/reports/clinics", None).await.0, if any { 200 } else { 403 }, "{role:?}");
    }
}

#[tokio::test]
async fn only_what_is_in_the_plan() {
    let w = Web::start("reports-plan", "reception").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let day = today();
    for r in REPORTS.iter().filter(|r| r.key != "summary") {
        let code = w.call(&owner, &format!("/reports/tables/{}?from={day}&to={day}", r.key), None).await.0;
        assert_eq!(code == 200, r.modules.is_empty(), "{} {code}", r.key);
    }
}
