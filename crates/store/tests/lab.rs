//! Port step 6a: laboratory — the starter catalog, a doctor's order billed with the visit, samples with accession
//! numbers, results with flags by sex and age (critical tells the doctor), a second person verifies, the report is
//! given and amended (old version kept), walk-ins with an outside doctor billed at the lab, rejected samples.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::catalog::{self, RangeInput, TestInput};
use clinicflow_store::repo::clinical::{self as cl, Complete};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput};
use clinicflow_store::repo::encounters::{self, CheckIn};
use clinicflow_store::repo::lab::{self, NewOrder, ResultIn};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::report_links;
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

    assert!(report_links::make(&db, &order_id, "u1").await.is_err(), "nothing to share before the report is given");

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

    let link = report_links::make(&db, &order_id, "u2").await.unwrap();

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
    let p1 = lab::printed(&db, &r1.id).await.unwrap();
    let p2 = lab::printed(&db, &r2.id).await.unwrap();
    assert_eq!((p1["replaced"].as_bool(), p1["letterhead"]["clinic"].as_str()), (Some(true), Some("Main")));
    assert_eq!((p2["version"].as_i64(), p2["reason"].as_str(), p2["replaced"].as_bool()), (Some(2), Some("Typing mistake"), Some(false)));

    // The link shared before the change opens the corrected report. Only a hash of its code is kept.
    let kept: String = sqlx::query_scalar("SELECT token_hash FROM report_links").fetch_one(db.pool()).await.unwrap();
    assert_ne!(kept, link.token);
    let seen = report_links::open(&db, &link.token).await.unwrap();
    assert!(seen.corrected && seen.rows.iter().any(|r| r.name == "Haemoglobin" && r.value.starts_with("12.4")));
    assert!(report_links::open(&db, "wrong").await.is_err() && report_links::open(&db, &kept).await.is_err());
    // An old one ends, and so does one that was stopped.
    let late = report_links::make(&db, &order_id, "u2").await.unwrap();
    assert_eq!(report_links::working(&db, &order_id).await.unwrap(), 2);
    let q = db.sql("UPDATE report_links SET expires_at = 1 WHERE token_hash = ?");
    sqlx::query(&q).bind(&kept).execute(db.pool()).await.unwrap();
    assert!(report_links::open(&db, &link.token).await.is_err() && report_links::open(&db, &late.token).await.is_ok());
    report_links::stop(&db, &order_id, "u2").await.unwrap();
    assert!(report_links::open(&db, &late.token).await.is_err());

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

    // The list is looked after: details, no doubles, and one not in use is no longer offered.
    let mut menon = lab::ReferrerInput {
        name: "dr. menon".into(),
        qualification: Some("MD".into()),
        hospital: Some(" ".into()),
        phone: Some("0483 270 0000".into()),
        is_active: true,
    };
    assert!(lab::save_referrer(&db, None, &menon).await.is_err(), "already in the list");
    let known = lab::referrers(&db).await.unwrap().remove(0);
    menon.name = "Dr. R. Menon".into();
    assert_eq!(lab::save_referrer(&db, Some(&known.id), &menon).await.unwrap(), known.id);
    let now = lab::referrers(&db).await.unwrap().remove(0);
    assert_eq!((now.name.as_str(), now.qualification.as_deref(), now.hospital), ("Dr. R. Menon", Some("MD"), None));
    menon.is_active = false;
    lab::save_referrer(&db, Some(&known.id), &menon).await.unwrap();
    assert!(lab::referring_doctors(&db).await.unwrap().is_empty() && lab::referrers(&db).await.unwrap().len() == 1);
    menon.name = " ".into();
    assert!(lab::save_referrer(&db, None, &menon).await.is_err() && lab::save_referrer(&db, Some("nobody"), &menon).await.is_err());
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

fn input(t: &catalog::TestFull) -> TestInput {
    TestInput {
        name: t.test.name.clone(),
        section: t.test.category.clone().unwrap_or_default(),
        specimen_type: t.test.specimen_type.clone(),
        container: t.test.container.clone().unwrap_or_default(),
        result_type: t.test.result_type.clone(),
        choices: t.choices.clone(),
        unit: t.test.unit.clone().unwrap_or_default(),
        decimals: t.test.decimals,
        tat_hours: t.test.tat_hours,
        orderable: t.test.is_orderable == 1,
        price: t.test.price,
        active: t.test.is_active == 1,
        components: t.components.clone(),
        ..Default::default()
    }
}

fn normal(low: &str, high: &str) -> RangeInput {
    RangeInput { sex: "any".into(), low: low.into(), high: high.into(), ..Default::default() }
}

#[tokio::test]
async fn the_list_is_edited_and_old_results_stay() {
    let (db, owner, main, dir) = company().await;
    let all = catalog::tests(&db).await.unwrap();
    let of = |code: &str| all.iter().find(|t| t.test.code == code).unwrap().clone();
    let (hb, cbc, fbs) = (of("HB"), of("CBC"), of("FBS"));
    assert!(cbc.components.contains(&hb.test.id) && !hb.used);

    // A new test: checked, its code unique, a new section, its price on the billing service.
    let mut esr = TestInput {
        code: "vitk".into(),
        name: "Vitamin K".into(),
        section: "Special tests".into(),
        specimen_type: "serum".into(),
        result_type: "numeric".into(),
        unit: "ng/mL".into(),
        decimals: 2,
        tat_hours: 48,
        orderable: true,
        active: true,
        ranges: vec![normal("0.13", "1.19")],
        ..Default::default()
    };
    assert!(catalog::save_test(&db, None, &esr).await.is_err(), "needs a price");
    esr.price = Some(90_000);
    assert!(catalog::save_test(&db, None, &TestInput { code: "hb".into(), ..esr.clone() }).await.is_err(), "code in use");
    assert!(catalog::save_test(&db, None, &TestInput { ranges: vec![normal("2", "1")], ..esr.clone() }).await.is_err());
    let choice = TestInput {
        result_type: "select".into(),
        choices: vec!["Negative".into(), "Positive".into()],
        ranges: vec![RangeInput { sex: "any".into(), text: "Nil".into(), ..Default::default() }],
        ..esr.clone()
    };
    assert!(catalog::save_test(&db, None, &choice).await.is_err(), "the normal result must be a choice");
    let id = catalog::save_test(&db, None, &esr).await.unwrap();
    let seen = lab::catalog(&db).await.unwrap().into_iter().find(|t| t.id == id).unwrap();
    assert_eq!((seen.code.as_str(), seen.category.as_deref(), seen.price), ("VITK", Some("Special tests"), Some(90_000)));

    // An order for CBC, with results.
    let mut tx = db.begin().await.unwrap();
    let new = NewPatient { name: "Ravi".into(), gender: Some("male".into()), birth_date: Some("1980-01-01".into()), ..Default::default() };
    let p = patients::create(&mut tx, &new, Some(&main), None).await.unwrap();
    let order = NewOrder { patient_id: p.id.clone(), tests: vec![cbc.test.id.clone()], ..Default::default() };
    let reg = lab::register(&mut tx, &order, &owner, &main, true, 0).await.unwrap();
    tx.commit().await.unwrap();
    lab::collect(&db, &reg.order_id, Some("u1")).await.unwrap();
    let o = lab::order(&db, &reg.order_id).await.unwrap();
    let name = hb.test.name.clone();
    let before = o.rows.iter().find(|r| r.name == name).unwrap().range.clone();
    lab::save_results(&db, &reg.order_id, &[val(&o, &name, "14.0")], Some("u1")).await.unwrap();

    // Haemoglobin now has results: its unit is locked, its normal values can change, and the result keeps its own.
    let mut t = input(&hb);
    t.ranges = vec![normal("15", "16")];
    assert!(catalog::save_test(&db, Some(&hb.test.id), &TestInput { unit: "g/L".into(), ..t.clone() }).await.is_err());
    catalog::save_test(&db, Some(&hb.test.id), &t).await.unwrap();
    let o = lab::order(&db, &reg.order_id).await.unwrap();
    assert_eq!(o.rows.iter().find(|r| r.name == name).unwrap().range, before);

    // The panel loses haemoglobin and gains sugar: the open order keeps the result it has and asks for the new test.
    let mut c = input(&cbc);
    c.components.retain(|x| x != &hb.test.id);
    c.components.push(fbs.test.id.clone());
    c.price = Some(35_000);
    catalog::save_test(&db, Some(&cbc.test.id), &c).await.unwrap();
    let o = lab::order(&db, &reg.order_id).await.unwrap();
    assert!(o.rows.iter().any(|r| r.name == name && r.value.is_some()) && o.rows.iter().any(|r| r.test_id == fbs.test.id));
    assert_eq!(o.bill_total, Some(30_000), "a new price is for new bills");
    c.components = vec![cbc.test.id.clone()];
    assert!(catalog::save_test(&db, Some(&cbc.test.id), &c).await.is_err(), "no panel in a panel");

    // Every value in, verified and given; a test added to the panel afterwards is not missing from that report.
    let vals: Vec<_> = o.rows.iter().filter(|r| r.value.is_none()).map(|r| val(&o, &r.name, "5")).collect();
    lab::save_results(&db, &reg.order_id, &vals, Some("u1")).await.unwrap();
    lab::verify(&db, &reg.order_id, "u2").await.unwrap();
    lab::release(&db, &reg.order_id, None, Some("u2")).await.unwrap();
    let n = lab::order(&db, &reg.order_id).await.unwrap().rows.len();
    c.components = cbc.components.iter().cloned().chain([fbs.test.id.clone(), id.clone()]).collect();
    catalog::save_test(&db, Some(&cbc.test.id), &c).await.unwrap();
    assert_eq!(lab::order(&db, &reg.order_id).await.unwrap().rows.len(), n);

    // Off: gone from ordering, and refused when an old screen still sends it.
    c.active = false;
    catalog::save_test(&db, Some(&cbc.test.id), &c).await.unwrap();
    assert!(!lab::catalog(&db).await.unwrap().iter().any(|t| t.id == cbc.test.id));
    let mut tx = db.begin().await.unwrap();
    assert!(lab::register(&mut tx, &order, &owner, &main, true, 0).await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}
