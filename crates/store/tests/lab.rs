//! Port step 6a: laboratory — the starter catalog, a doctor's order billed with the visit, samples with accession
//! numbers, results with flags by sex and age (critical tells the doctor), a second person verifies, the report is
//! given and amended (old version kept), walk-ins with an outside doctor billed at the lab, rejected samples.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::clinical::{self as cl, Complete};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput};
use clinicflow_store::repo::encounters::{self, CheckIn};
use clinicflow_store::repo::lab::{self, NewOrder, ResultIn};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::{admin, setup};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-lab-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    let c = setup::Company {
        name: "Care Clinics".into(),
        code: "CCL".into(),
        clinic_name: "Main".into(),
        clinic_code: "MAIN".into(),
        owner_name: "Owner".into(),
        owner_email: "owner@care.test".into(),
        owner_password: "owner-pass-1".into(),
    };
    let owner = setup::company(&db, &c).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics").fetch_one(db.pool()).await.unwrap();
    (db, owner, main, dir)
}

fn val(o: &lab::Order, name: &str, value: &str) -> ResultIn {
    let r = o.rows.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("no row {name}"));
    ResultIn { item_id: r.item_id.clone(), test_id: r.test_id.clone(), value: value.into(), comment: None }
}

#[tokio::test]
async fn lab_order_to_report() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();

    // The starter catalog: 17 tests to order on their own and 5 panels; the price comes from the billing service.
    let cat = lab::catalog(&db).await.unwrap();
    assert_eq!(cat.len(), 22);
    lab::provision(&db).await.unwrap();
    assert_eq!(lab::catalog(&db).await.unwrap().len(), 22, "provision runs once");
    let id_of = |code: &str| cat.iter().find(|t| t.code == code).unwrap().id.clone();
    assert_eq!(cat.iter().find(|t| t.code == "CBC").unwrap().price, Some(30_000));

    let mut tx = db.begin().await.unwrap();
    let p = patients::create(
        &mut tx,
        &NewPatient {
            name: "Fathima".into(),
            phone: Some("98950 11111".into()),
            gender: Some("female".into()),
            birth_date: Some("1992-04-10".into()),
            ..Default::default()
        },
        Some(&main),
        None,
    )
    .await
    .unwrap();
    let e = encounters::check_in(
        &mut tx,
        &CheckIn {
            patient_id: p.id.clone(),
            practitioner_id: d.id.clone(),
            clinic_id: Some(main.clone()),
            reason: String::new(),
            pay_first: false,
            charges: vec![],
            follow_up: false,
        },
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // The doctor orders tests at Complete: one lab order, charged on the visit's bill.
    let done = Complete { lab_tests: vec![id_of("FBS"), id_of("HBA1C"), id_of("CBC")], ..Default::default() };
    cl::complete(&db, &e.id, &done, None).await.unwrap();
    let (counts, cards) = lab::worklist(&db, "collect", None).await.unwrap();
    assert_eq!(counts.iter().find(|c| c.0 == "collect").unwrap().1, 1);
    let order_id = cards[0].id.clone();
    assert!(cards[0].order_no.contains("/LAB/"), "{}", cards[0].order_no);
    assert_eq!(cards[0].doctor.as_deref(), Some("Anu Mathew"));
    let o = lab::order(&db, &order_id).await.unwrap();
    assert_eq!(o.bill_total, Some(30_000 + 8_000 + 45_000 + 30_000), "consultation and lab lines on the visit bill");
    assert_eq!(o.rows.len(), 2 + 5, "FBS, HbA1c and the 5 CBC parts");
    assert!(lab::save_results(&db, &order_id, &[val(&o, "Fasting blood glucose", "168")], Some("u1")).await.is_err(), "sample first");

    // Samples: fluoride tube for sugar, one EDTA tube shared by HbA1c and CBC.
    let sp = lab::collect(&db, &order_id, Some("u1")).await.unwrap();
    assert_eq!(sp.len(), 2);
    assert!(lab::collect(&db, &order_id, Some("u1")).await.is_err(), "nothing left to collect");
    assert_eq!(lab::worklist(&db, "results", Some(&sp[0].accession_no)).await.unwrap().1.len(), 1, "barcode search");

    // Results: flags from her range (adult female); a critical value; wrong inputs refused.
    let o = lab::order(&db, &order_id).await.unwrap();
    assert!(lab::save_results(&db, &order_id, &[val(&o, "HbA1c", "7.95")], Some("u1")).await.is_err(), "one decimal place");
    let o = lab::save_results(&db, &order_id, &[val(&o, "Fasting blood glucose", "168"), val(&o, "HbA1c", "7.9"), val(&o, "Haemoglobin", "6.5")], Some("u1"))
        .await
        .unwrap();
    let flag = |o: &lab::Order, n: &str| o.rows.iter().find(|r| r.name == n).unwrap().flag.clone().unwrap_or_default();
    assert_eq!((flag(&o, "Fasting blood glucose").as_str(), flag(&o, "HbA1c").as_str(), flag(&o, "Haemoglobin").as_str()), ("H", "H", "LL"));
    assert_eq!(o.rows.iter().find(|r| r.name == "Haemoglobin").unwrap().range, "12.0 – 15.0");
    assert_eq!(o.card.status, "in_process");
    let o = lab::save_results(
        &db,
        &order_id,
        &[
            val(&o, "Haemoglobin", "11.0"),
            val(&o, "Total leucocyte count", "8.2"),
            val(&o, "RBC count", "4.20"),
            val(&o, "Haematocrit (PCV)", "38.0"),
            val(&o, "Platelet count", "250"),
        ],
        Some("u1"),
    )
    .await
    .unwrap();
    assert_eq!(o.card.status, "to_verify");

    // Verify: not by the person who typed them.
    assert!(lab::verify(&db, &order_id, "u1").await.is_err());
    let o = lab::verify(&db, &order_id, "u2").await.unwrap();
    assert_eq!(o.card.status, "verified");
    assert!(lab::save_results(&db, &order_id, &[val(&o, "HbA1c", "8.0")], Some("u1")).await.is_err(), "verified values are locked");

    // Give the report; the consultation sees what is out of range.
    let r1 = lab::release(&db, &order_id, Some("Diabetes, poorly controlled"), Some("u2")).await.unwrap();
    assert_eq!((r1.report_version, r1.status.as_str()), (1, "final"));
    let seen = lab::of_patient(&db, &p.id, 5).await.unwrap();
    let abn = seen[0].abnormal.clone().unwrap();
    assert!(abn.contains("HbA1c 7.9 H") && abn.contains("Haemoglobin 11.0 L"), "{abn}");

    // Amend: a new version, the old one superseded.
    assert!(lab::amend(&db, &order_id, &[], "  ", "u2").await.is_err());
    let o = lab::order(&db, &order_id).await.unwrap();
    let r2 = lab::amend(&db, &order_id, &[val(&o, "Haemoglobin", "12.4")], "Typing mistake", "u2").await.unwrap();
    assert_eq!((r2.report_version, r2.status.as_str()), (2, "amended"));
    let o = lab::order(&db, &order_id).await.unwrap();
    assert_eq!(o.reports.iter().map(|r| r.status.as_str()).collect::<Vec<_>>(), vec!["amended", "superseded"]);
    assert_eq!(flag(&o, "Haemoglobin"), "N");
    let (_, snap) = lab::report_snapshot(&db, &r1.id).await.unwrap();
    assert!(snap.to_string().contains("11.0"), "version 1 keeps what was given");

    // Walk-in with an outside doctor typed in: billed and paid at the lab.
    let pay = serde_json::from_value(serde_json::json!({"method": "cash"})).unwrap();
    let mut tx = db.begin().await.unwrap();
    let reg = lab::register(
        &mut tx,
        &NewOrder {
            patient_id: p.id.clone(),
            tests: vec![id_of("NS1"), id_of("CRP")],
            referring_doctor_name: Some("Dr. Menon".into()),
            payment: Some(pay),
            ..Default::default()
        },
        &owner,
        &main,
        true,
        0,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!((reg.bill.total, reg.bill.balance), (100_000, 0));
    assert_eq!(lab::referring_doctors(&db).await.unwrap().len(), 1);
    let o = lab::order(&db, &reg.order_id).await.unwrap();
    assert_eq!(o.card.doctor.as_deref(), Some("Dr. Menon"));
    lab::collect(&db, &reg.order_id, Some("u1")).await.unwrap();
    let o = lab::order(&db, &reg.order_id).await.unwrap();
    assert!(lab::save_results(&db, &reg.order_id, &[val(&o, "Dengue NS1 antigen", "maybe")], Some("u1")).await.is_err(), "pick a choice");
    let o = lab::save_results(&db, &reg.order_id, &[val(&o, "Dengue NS1 antigen", "positive")], Some("u1")).await.unwrap();
    assert_eq!(flag(&o, "Dengue NS1 antigen"), "A");

    // A rejected sample sends its tests back to Collect and clears their results.
    assert!(lab::reject(&db, &o.specimens[0].id, "", Some("u1")).await.is_err());
    lab::reject(&db, &o.specimens[0].id, "Haemolysed", Some("u1")).await.unwrap();
    let o = lab::order(&db, &reg.order_id).await.unwrap();
    assert_eq!(o.card.status, "registered");
    assert!(o.rows.iter().all(|r| r.value.is_none()));

    let _ = std::fs::remove_dir_all(dir);
}
