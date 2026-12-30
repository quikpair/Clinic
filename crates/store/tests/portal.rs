//! Port step 8c: the patient portal — only a portal code signs in, only the people registered with that number are
//! seen (not those it is a contact for, nor anyone after the number changes), only given reports open and opening
//! one is logged, cancelling up to an hour before, signing out. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::repo::{bookings, demo, lab, patient_record, portal, prescription};
use clinicflow_store::{Db, StoreError, today};

const PHONE: &str = "+919811100001";

async fn seeded() -> (Db, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-portal-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    (db, dir)
}

#[tokio::test]
async fn patients_see_only_their_own() {
    let (db, dir) = seeded().await;
    // Two patients of the demo; the first has a lab report given, and another order still in the lab.
    let me: String = sqlx::query_scalar("SELECT id FROM patients ORDER BY mrn LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let fbs = lab::catalog(&db).await.unwrap().into_iter().find(|t| t.code == "FBS").unwrap().id;
    let new = |test: &str| -> lab::NewOrder { serde_json::from_value(serde_json::json!({"patient_id": me, "tests": [test], "packages": []})).unwrap() };
    let mut tx = db.begin().await.unwrap();
    lab::register(&mut tx, &new(&fbs), "u1", &main, true, 0).await.unwrap();
    tx.commit().await.unwrap();
    let order = lab::of_patient(&db, &me, 1).await.unwrap().remove(0).order_id;
    lab::collect(&db, &order, Some("u1")).await.unwrap();
    let row = lab::order(&db, &order).await.unwrap().rows.remove(0);
    let value = lab::ResultIn { item_id: row.item_id, test_id: row.test_id, value: "168".into(), comment: None };
    lab::save_results(&db, &order, &[value], Some("u1")).await.unwrap();
    lab::verify(&db, &order, "u2").await.unwrap();
    lab::release(&db, &order, None, Some("u2")).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    lab::register(&mut tx, &new(&fbs), "u1", &main, true, 0).await.unwrap();
    tx.commit().await.unwrap();
    let other: String = sqlx::query_scalar(&db.sql("SELECT id FROM patients WHERE id <> ? ORDER BY mrn LIMIT 1")).bind(&me).fetch_one(db.pool()).await.unwrap();
    sqlx::query(&db.sql("UPDATE patients SET phone_e164 = ? WHERE id = ?")).bind(PHONE).bind(&me).execute(db.pool()).await.unwrap();
    // This phone is also the other patient's contact person.
    let c: patient_record::NewContact = serde_json::from_value(serde_json::json!({"type": "phone", "value": PHONE, "label": "Son"})).unwrap();
    patient_record::add_contact(&db, &other, &c, None).await.unwrap();

    // A booking or kiosk code does not sign in here.
    bookings::otp_send(&db, PHONE, "111111").await.unwrap();
    assert!(portal::sign_in(&db, PHONE, "111111", "pat_x").await.is_err());
    portal::code_send(&db, "98111 00001", "222222").await.unwrap();
    assert!(portal::sign_in(&db, PHONE, "333333", "pat_x").await.is_err());
    assert_eq!(portal::sign_in(&db, PHONE, "222222", "pat_a").await.unwrap(), PHONE);
    assert!(portal::sign_in(&db, PHONE, "222222", "pat_b").await.is_err(), "a code works once");
    assert_eq!(portal::phone_of(&db, "pat_a").await.unwrap(), PHONE);
    assert!(portal::phone_of(&db, "pat_x").await.is_err());
    let stored: String = sqlx::query_scalar("SELECT token_hash FROM portal_sessions").fetch_one(db.pool()).await.unwrap();
    assert_ne!(stored, "pat_a");

    let people = portal::people(&db, PHONE).await.unwrap();
    assert_eq!(people.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), [me.as_str()], "not the person this phone is a contact for");
    assert!(matches!(portal::overview(&db, PHONE, &other).await, Err(StoreError::NotFound)));

    // Someone else in the family, on the same number. The same name again is the same person.
    let person = |v: serde_json::Value| -> portal::NewPerson { serde_json::from_value(v).unwrap() };
    let baby = person(serde_json::json!({"name": " Baby  Amina ", "gender": "female", "age": 0}));
    let id = portal::add_person(&db, PHONE, &baby).await.unwrap();
    assert_eq!(portal::add_person(&db, PHONE, &baby).await.unwrap(), id);
    let family = portal::people(&db, PHONE).await.unwrap();
    assert!(family.len() == people.len() + 1 && family.iter().any(|p| p.id == id && p.name == "Baby Amina" && !p.mrn.is_empty()));
    assert!(portal::overview(&db, PHONE, &id).await.unwrap().visits.is_empty());
    assert!(portal::add_person(&db, "+919811199999", &baby).await.is_err(), "a number the clinic does not know");
    for bad in [
        serde_json::json!({"name": " ", "gender": "male", "age": 4}),
        serde_json::json!({"name": "Ali", "gender": "x", "age": 4}),
        serde_json::json!({"name": "Ali", "gender": "male"}),
        serde_json::json!({"name": "Ali", "gender": "male", "age": 200}),
        serde_json::json!({"name": "Ali", "gender": "male", "birth_date": "2999-01-01"}),
    ] {
        assert!(portal::add_person(&db, PHONE, &person(bad)).await.is_err());
    }
    for n in family.len()..10 {
        portal::add_person(&db, PHONE, &person(serde_json::json!({"name": format!("Person {n}"), "gender": "other", "birth_date": "2001-02-03"})))
            .await
            .unwrap();
    }
    assert!(portal::add_person(&db, PHONE, &person(serde_json::json!({"name": "One More", "gender": "male", "age": 4}))).await.is_err());

    let o = portal::overview(&db, PHONE, &me).await.unwrap();
    assert!(o.reports.iter().any(|r| r.kind == "lab" && r.id == order));
    let r = portal::report(&db, PHONE, &me, "lab", &order).await.unwrap();
    assert!(!r.rows.is_empty());
    let log = patient_record::access_log(&db, &me).await.unwrap();
    assert!(log.iter().any(|a| a.action == "portal"));
    // The prescription of a finished visit as a PDF: never someone else's, nor of a visit still going on.
    let done = o.visits.iter().find(|v| v.paper).expect("a finished visit").id.clone();
    let p = prescription::for_patient(&db, PHONE, &me, &done).await.unwrap();
    assert!(p.bytes.starts_with(b"%PDF-") && p.name.starts_with("Prescription ") && p.name.ends_with(".pdf"));
    assert!(prescription::for_patient(&db, PHONE, &other, &done).await.is_err());
    let open: Option<String> = sqlx::query_scalar("SELECT id FROM encounters WHERE status <> 'finished' LIMIT 1").fetch_optional(db.pool()).await.unwrap();
    assert!(prescription::pdf(&db, &open.expect("a visit going on")).await.is_err());
    // Someone else's report, or one asked for under the wrong person.
    assert!(portal::report(&db, PHONE, &other, "lab", &order).await.is_err());
    assert!(portal::report(&db, PHONE, &me, "bill", &order).await.is_err());
    // Work still in the lab is not listed.
    let waiting = lab::of_patient(&db, &me, 50).await.unwrap().into_iter().filter(|l| l.report_id.is_none()).map(|l| l.order_id).collect::<Vec<_>>();
    assert_eq!(waiting.len(), 1);
    assert!(!o.reports.iter().any(|r| waiting.contains(&r.id)));

    // The desk changes the number: the session no longer opens the records.
    sqlx::query(&db.sql("UPDATE patients SET phone_e164 = ? WHERE id = ?")).bind("+919811100009").bind(&me).execute(db.pool()).await.unwrap();
    assert!(portal::overview(&db, PHONE, &me).await.is_err());

    // Cancelling: someone else's booking is not found.
    let theirs: Option<String> =
        sqlx::query_scalar("SELECT id FROM appointments WHERE status IN ('booked', 'confirmed') LIMIT 1").fetch_optional(db.pool()).await.unwrap();
    if let Some(id) = theirs {
        assert!(portal::cancel(&db, PHONE, &id).await.is_err());
    }

    portal::code_send(&db, PHONE, "444444").await.unwrap();
    portal::sign_in(&db, PHONE, "444444", "pat_c").await.unwrap();
    portal::sign_out(&db, "pat_c", true).await.unwrap();
    assert!(portal::phone_of(&db, "pat_a").await.is_err(), "signed out everywhere");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn checking_in_and_shared_documents() {
    let (db, dir) = seeded().await;
    let me: String = sqlx::query_scalar("SELECT id FROM patients ORDER BY mrn DESC LIMIT 1").fetch_one(db.pool()).await.unwrap();
    // The first free time in the coming week.
    let mut id = String::new();
    'week: for doctor in clinicflow_store::repo::encounters::practitioners(&db, None).await.unwrap() {
        let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY id LIMIT 1").fetch_one(db.pool()).await.unwrap();
        for n in 1..8 {
            let date = clinicflow_domain::booking::add_days(&today(), n).unwrap();
            let Ok(day) = bookings::availability(&db, &doctor.id, &clinic, &date).await else { continue };
            if let Some(slot) = day.slots.into_iter().find(|s| s.free) {
                let b = bookings::BookInput {
                    patient_id: me.clone(),
                    practitioner_id: doctor.id.clone(),
                    clinic_id: clinic,
                    date,
                    time: Some(slot.time),
                    ..Default::default()
                };
                id = bookings::book(&db, &b, None).await.unwrap().id;
                break 'week;
            }
        }
    }
    assert!(!id.is_empty(), "a doctor with free times");
    let other: String = sqlx::query_scalar(&db.sql("SELECT id FROM patients WHERE id <> ? ORDER BY mrn LIMIT 1")).bind(&me).fetch_one(db.pool()).await.unwrap();
    for (phone, who) in [(PHONE, &me), ("+919811100002", &other)] {
        sqlx::query(&db.sql("UPDATE patients SET phone_e164 = ? WHERE id = ?")).bind(phone).bind(who).execute(db.pool()).await.unwrap();
    }
    let day = async |d: &str| {
        let q = db.sql("UPDATE appointments SET starts_at = ? WHERE id = ?");
        sqlx::query(&q).bind(format!("{d}T23:59")).bind(&id).execute(db.pool()).await.unwrap();
    };
    let of_mine = async || portal::overview(&db, PHONE, &me).await.unwrap().upcoming.into_iter().find(|u| u.id == id);

    // Only today's, only theirs, once.
    day("2099-01-01").await;
    assert!(!of_mine().await.unwrap().can_check_in);
    assert!(portal::check_in(&db, PHONE, &id).await.is_err(), "not today");
    day(&today()).await;
    assert!(of_mine().await.unwrap().can_check_in);
    assert!(matches!(portal::check_in(&db, "+919811100002", &id).await, Err(StoreError::NotFound)));
    let place = portal::check_in(&db, PHONE, &id).await.unwrap();
    assert!(portal::check_in(&db, PHONE, &id).await.is_err(), "once");
    let o = portal::overview(&db, PHONE, &me).await.unwrap();
    assert!(o.pay_at_desk || !o.tokens.is_empty());
    assert_eq!(place.is_none(), o.pay_at_desk);

    // Documents: only what staff shared, only to them.
    let file = patient_record::StoredFile {
        id: clinicflow_domain::new_id(),
        disk: "local".into(),
        node: "test".into(),
        path: "x/scan.pdf".into(),
        original_name: "scan.pdf".into(),
        mime: "application/pdf".into(),
        size: 10,
        checksum: "0".into(),
    };
    let info = patient_record::DocumentInfo { category: "id_proof".into(), title: "Referral letter".into(), document_date: None };
    let d = patient_record::add_document(&db, &me, &info, &file, None, None).await.unwrap();
    assert!(portal::overview(&db, PHONE, &me).await.unwrap().documents.is_empty());
    assert!(patient_record::open_portal_document(&db, &me, &d.id).await.is_err());
    patient_record::show_in_portal(&db, &me, &d.id, false, true, None).await.unwrap();
    let shown = portal::overview(&db, PHONE, &me).await.unwrap().documents;
    assert_eq!((shown.len(), shown[0].title.as_str(), shown[0].pdf), (1, "Referral letter", true));
    assert_eq!(patient_record::open_portal_document(&db, &me, &d.id).await.unwrap().1, "x/scan.pdf");
    assert!(patient_record::open_portal_document(&db, &other, &d.id).await.is_err());
    patient_record::show_in_portal(&db, &me, &d.id, false, false, None).await.unwrap();
    assert!(patient_record::open_portal_document(&db, &me, &d.id).await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}
