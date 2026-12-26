//! The staff task list: for a person or a team, what each sees, late ones first, and only the first Done counts.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::repo::demo;
use clinicflow_store::repo::tasks::{self, NewTask};
use clinicflow_store::{Db, StoreError, today};

#[tokio::test]
async fn tasks_for_people_and_teams() {
    let dir = std::env::temp_dir().join(format!("cf-tasks-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    let user =
        async |email: &str| -> String { sqlx::query_scalar(&db.sql("SELECT id FROM users WHERE email = ?")).bind(email).fetch_one(db.pool()).await.unwrap() };
    let (owner, desk, lab) = (user("owner@demo").await, user("reception@demo").await, user("lab@demo").await);
    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY id LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let patient: String = sqlx::query_scalar("SELECT id FROM patients ORDER BY mrn LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let who = tasks::options(&db, &clinic).await.unwrap();
    assert!(who.teams.iter().any(|t| t.id == "receptionist") && who.people.iter().any(|p| p.id == lab));

    // Refused: no words, nobody or both, a day gone by, a day that is none, someone unknown.
    let team = NewTask { title: "Call about the report".into(), role: Some("receptionist".into()), ..Default::default() };
    for bad in [
        NewTask { title: "  ".into(), ..team.clone() },
        NewTask { role: None, ..team.clone() },
        NewTask { user_id: Some(lab.clone()), ..team.clone() },
        NewTask { due_on: Some("2020-01-01".into()), ..team.clone() },
        NewTask { due_on: Some("2099-02-31".into()), ..team.clone() },
        NewTask { role: None, user_id: Some("nobody".into()), ..team.clone() },
    ] {
        assert!(matches!(tasks::add(&db, &clinic, &bad, &owner).await, Err(StoreError::Invalid(_))), "{bad:?}");
    }

    // For a team: everyone with the role sees it, others do not.
    let no_date = tasks::add(&db, &clinic, &team, &owner).await.unwrap();
    let dated = tasks::add(&db, &clinic, &NewTask { due_on: Some(today()), patient_id: Some(patient.clone()), ..team.clone() }, &owner).await.unwrap();
    let mine = tasks::list(&db, &desk, "mine", true).await.unwrap();
    assert_eq!(mine.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), [dated.as_str(), no_date.as_str()], "dated first");
    assert_eq!((mine[0].patient_id.as_ref(), mine[0].team.is_some()), (Some(&patient), true));
    assert!(tasks::list(&db, &desk, "mine", false).await.unwrap()[0].patient_name.is_none(), "without the right to see patients");
    assert!(tasks::list(&db, &lab, "mine", true).await.unwrap().is_empty());
    assert_eq!(tasks::list(&db, &owner, "given", true).await.unwrap().len(), 2);
    assert_eq!((tasks::due(&db, &desk).await.unwrap(), tasks::due(&db, &lab).await.unwrap()), (1, 0));

    // Done: not by someone it is not for; once.
    assert!(matches!(tasks::done(&db, &dated, &lab).await, Err(StoreError::NotFound)));
    tasks::done(&db, &dated, &desk).await.unwrap();
    let Err(StoreError::Conflict(m)) = tasks::done(&db, &dated, &owner).await else { panic!("done twice") };
    assert_eq!(m, "Anu already did this");
    assert_eq!(tasks::due(&db, &desk).await.unwrap(), 0);
    let finished = tasks::list(&db, &owner, "done", true).await.unwrap();
    assert_eq!((finished.len(), finished[0].done_by.as_deref()), (1, Some("Anu")));

    // For one person.
    tasks::add(&db, &clinic, &NewTask { title: "Order tubes".into(), user_id: Some(lab.clone()), ..Default::default() }, &desk).await.unwrap();
    assert_eq!(tasks::list(&db, &lab, "mine", true).await.unwrap()[0].from_name.as_deref(), Some("Anu"));
    let _ = std::fs::remove_dir_all(dir);
}
