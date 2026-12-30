//! Port step 6b: radiology — the starter catalog and rooms, a walk-in with an outside doctor billed at the desk,
//! free times and room clashes, start and finish (the draft report from the template), sign (needs an impression,
//! tells the doctor), amend (old version kept), cancel, and the doctor's scan from Complete on the visit's bill.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::clinical::{self as cl, Complete};
use clinicflow_store::repo::closures::{self, ClosureInput};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput};
use clinicflow_store::repo::encounters::{self, CheckIn};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::radiology::{self as rad, NewScanOrder, ReportIn};
use clinicflow_store::repo::{admin, setup};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-rad-{}", clinicflow_domain::new_id()));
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

fn tomorrow() -> String {
    clinicflow_store::day_of(clinicflow_store::now_ms() + 86_400_000)
}

#[tokio::test]
async fn scan_order_to_signed_report() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();

    // Starter catalog (15 scans, priced) and three rooms for the clinic.
    let cat = rad::catalog(&db).await.unwrap();
    assert_eq!(cat.len(), 15);
    let id_of = |code: &str| cat.iter().find(|s| s.code == code).unwrap().id.clone();
    assert_eq!(cat.iter().find(|s| s.code == "US-ABD").unwrap().price, Some(120_000));
    let rooms = rad::rooms(&db).await.unwrap();
    assert_eq!(rooms.len(), 3);
    let usg = rooms.iter().find(|r| r.modalities.contains("ultrasound")).unwrap().id.clone();

    let mut tx = db.begin().await.unwrap();
    let p = patients::create(
        &mut tx,
        &NewPatient {
            name: "Mary Thomas".into(),
            phone: Some("98950 22222".into()),
            gender: Some("female".into()),
            birth_date: Some("1980-02-01".into()),
            ..Default::default()
        },
        Some(&main),
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Walk-in with an outside doctor typed in, paid at the desk.
    let pay = serde_json::from_value(serde_json::json!({"method": "cash"})).unwrap();
    let mut tx = db.begin().await.unwrap();
    let reg = rad::register(
        &mut tx,
        &NewScanOrder {
            patient_id: p.id.clone(),
            scans: vec![id_of("US-ABD"), id_of("XR-CHEST")],
            referring_doctor_name: Some("Dr. Menon".into()),
            clinical_notes: Some("Pain right upper abdomen".into()),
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
    assert_eq!((reg.bill.total, reg.bill.balance), (155_000, 0));
    assert!(reg.order_no.contains("/RAD/"), "{}", reg.order_no);
    let (counts, cards) = rad::worklist(&db, "book", None).await.unwrap();
    assert_eq!(counts[0], ("book".to_string(), 2));
    let us = cards.iter().find(|c| c.scan == "Ultrasound whole abdomen").unwrap().clone();
    assert_eq!(us.doctor.as_deref(), Some("Dr. Menon"));
    assert!(us.accession_no.len() <= 16 && us.accession_no.contains('R'), "{}", us.accession_no);
    let xr = cards.iter().find(|c| c.scan.starts_with("X-ray")).unwrap().clone();
    assert_eq!(rad::worklist(&db, "today", Some(&us.accession_no)).await.unwrap().1.len(), 1, "slip barcode search");

    // Book tomorrow 11:00 in the USG room; the times it covers are taken; a clash is refused.
    let day = tomorrow();
    let s = rad::slots(&db, &usg, &day, 20, None).await.unwrap();
    assert_eq!(s.first().unwrap().label, "08:00");
    let at = s.iter().find(|x| x.label == "11:00").unwrap().starts_at;
    let e = rad::book(&db, &us.id, &usg, at).await.unwrap();
    assert_eq!((e.card.status.as_str(), e.card.room.as_deref()), ("booked", Some("USG room")));
    let s = rad::slots(&db, &usg, &day, 20, None).await.unwrap();
    assert!(!s.iter().find(|x| x.label == "11:00").unwrap().free);
    assert!(s.iter().find(|x| x.label == "11:20").unwrap().free);
    assert!(rad::book(&db, &xr.id, &usg, at + 10 * 60_000).await.is_err(), "overlaps the ultrasound");
    assert!(rad::book(&db, &xr.id, &usg, at - 6 * 3_600_000).await.is_err(), "before 08:00");
    assert_eq!(rad::worklist(&db, "upcoming", None).await.unwrap().1.len(), 1);
    // The day by room: every room is there, the scan is in its own with its end time; other days are free.
    let rooms = rad::day_by_room(&db, &day).await.unwrap();
    assert_eq!(rooms.len(), rad::rooms(&db).await.unwrap().len());
    for r in &rooms {
        let scans: Vec<_> = r.scans.iter().map(|s| (s.card.id.as_str(), s.ends_at)).collect();
        assert_eq!(scans, if r.id == usg { vec![(us.id.as_str(), at + e.duration_minutes * 60_000)] } else { vec![] });
    }
    assert!(rad::day_by_room(&db, &clinicflow_store::today()).await.unwrap().iter().all(|r| r.scans.is_empty()));
    assert!(rad::day_by_room(&db, "someday").await.is_err());

    // The clinic closes tomorrow 10:30–12:00: the booked scan is shown and stays, the desk is told, no times then.
    let tech = admin::StaffInput {
        name: "Tech".into(),
        email: "tech@care.test".into(),
        phone: None,
        password: Some("tech-pass-12".into()),
        roles: vec![admin::Grant { role: "radiology_technician".into(), clinic_id: Some(main.clone()) }],
        default_clinic: None,
        never_signs_in: false,
    };
    admin::save_staff(&db, &all, &owner, None, &tech).await.unwrap();
    let c = ClosureInput {
        from_date: day.clone(),
        from_time: "10:30".into(),
        to_time: "12:00".into(),
        reason: "Power cut".into(),
        cancel: true,
        ..Default::default()
    };
    let met = closures::preview_scans(&db, &main, &c).await.unwrap();
    assert_eq!((met.len(), met[0].patient_name.as_str(), met[0].starts_at), (1, "Mary Thomas", at));
    let early = ClosureInput { to_time: "11:00".into(), ..c.clone() };
    assert!(closures::preview_scans(&db, &main, &early).await.unwrap().is_empty(), "over when the scan starts");
    let closed = closures::add(&db, &main, &c, &owner).await.unwrap();
    assert_eq!(rad::exam(&db, &us.id).await.unwrap().card.status, "booked");
    let told: i64 =
        sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM app_notifications WHERE title LIKE '1 scan is booked%'").fetch_one(db.pool()).await.unwrap();
    assert_eq!(told, 1);
    let s = rad::slots(&db, &usg, &day, 20, None).await.unwrap();
    let slot = |l: &str| s.iter().find(|x| x.label == l).unwrap().clone();
    assert!(slot("10:00").free && slot("12:00").free);
    assert_eq!((slot("10:20").free, slot("11:40").free, slot("10:20").closed.as_deref()), (false, false, Some("Power cut")));
    let e = rad::book(&db, &xr.id, &usg, at + 30 * 60_000).await.unwrap_err().to_string();
    assert!(e.contains("Power cut"), "{e}");
    closures::remove(&db, &main, &closed.id).await.unwrap();
    assert!(rad::slots(&db, &usg, &day, 20, None).await.unwrap().iter().all(|x| x.closed.is_none()));

    // Cancel needs a reason; the X-ray is cancelled.
    assert!(rad::cancel(&db, &xr.id, " ").await.is_err());
    rad::cancel(&db, &xr.id, "Patient declined").await.unwrap();

    // Scan: start, done; the draft report starts from the template.
    assert!(rad::done(&db, &us.id, None, "tech").await.is_err(), "start first");
    rad::start(&db, &us.id, "tech").await.unwrap();
    let e = rad::done(&db, &us.id, Some("Patient fasting"), "tech").await.unwrap();
    assert_eq!(e.card.status, "done");
    assert!(e.reports[0].findings.clone().unwrap().starts_with("Liver:"));
    assert_eq!(rad::worklist(&db, "report", None).await.unwrap().1.len(), 1);

    // Draft, then sign (impression required).
    let mut r = ReportIn { findings: Some("Gallbladder: multiple calculi.".into()), impression: None, advice: None, urgent: false };
    rad::save_report(&db, &us.id, &r).await.unwrap();
    assert!(rad::sign(&db, &us.id, &r, "rad").await.is_err());
    r.impression = Some("Cholelithiasis.".into());
    let v1 = rad::sign(&db, &us.id, &r, "rad").await.unwrap();
    assert_eq!((v1.report_version, v1.status.as_str()), (1, "final"));
    assert!(rad::save_report(&db, &us.id, &r).await.is_err(), "signed reports are locked");
    let e = rad::exam(&db, &us.id).await.unwrap();
    assert_eq!(e.card.status, "reported");
    let order_status: String = sqlx::query_scalar("SELECT status FROM scan_orders WHERE id = $1").bind(&reg.order_id).fetch_one(db.pool()).await.unwrap();
    assert_eq!(order_status, "done");

    // Amend: a new version; the old one kept unchanged.
    let r2 = ReportIn { impression: Some("Cholelithiasis with wall thickening.".into()), ..r.clone() };
    assert!(rad::amend(&db, &us.id, &r2, "", "rad").await.is_err());
    let v2 = rad::amend(&db, &us.id, &r2, "Wall measured again", "rad").await.unwrap();
    assert_eq!((v2.report_version, v2.status.as_str()), (2, "amended"));
    let e = rad::exam(&db, &us.id).await.unwrap();
    assert_eq!(e.reports.iter().map(|r| r.status.as_str()).collect::<Vec<_>>(), vec!["amended", "superseded"]);
    let snap = rad::report_snapshot(&db, &v1.id).await.unwrap();
    assert_eq!(snap["impression"], "Cholelithiasis.");
    let paper = rad::printed(&db, &v1.id).await.unwrap();
    assert_eq!((paper["replaced"].as_bool(), paper["letterhead"]["clinic"].as_str()), (Some(true), Some("Main")));

    // The doctor orders a scan at Complete: on the visit's bill, waiting to be booked; the consultation shows it.
    let mut tx = db.begin().await.unwrap();
    let enc = encounters::check_in(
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
    cl::complete(&db, &enc.id, &Complete { scans: vec![id_of("CT-BRAIN")], scans_urgent: true, ..Default::default() }, None).await.unwrap();
    let (_, cards) = rad::worklist(&db, "book", None).await.unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!((cards[0].priority.as_str(), cards[0].doctor.as_deref(), cards[0].source.as_str()), ("urgent", Some("Anu Mathew"), "doctor"));
    let e = rad::exam(&db, &cards[0].id).await.unwrap();
    assert_eq!(e.bill_total, Some(30_000 + 250_000));
    let seen = rad::of_patient(&db, &p.id, 5).await.unwrap();
    assert_eq!(seen.len(), 2, "cancelled X-ray left out");
    assert_eq!(seen.iter().find(|s| s.status == "reported").unwrap().impression.as_deref(), Some("Cholelithiasis with wall thickening."));

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn scans_and_rooms_are_edited() {
    use clinicflow_store::repo::catalog::{self, RoomInput, ScanInput};
    let (db, owner, main, dir) = company().await;
    let new = ScanInput {
        code: "us-thy".into(),
        name: "Thyroid ultrasound".into(),
        modality: "ultrasound".into(),
        duration_minutes: 20,
        price: Some(90_000),
        active: true,
        ..Default::default()
    };
    assert!(catalog::save_scan(&db, None, &ScanInput { duration_minutes: 2, ..new.clone() }).await.is_err());
    let id = catalog::save_scan(&db, None, &new).await.unwrap();
    assert!(catalog::save_scan(&db, None, &new).await.is_err(), "code in use");
    let more = ScanInput { price: Some(95_000), template: "Both lobes normal.".into(), ..new.clone() };
    catalog::save_scan(&db, Some(&id), &more).await.unwrap();
    let s = rad::catalog(&db).await.unwrap().into_iter().find(|s| s.id == id).unwrap();
    assert_eq!((s.code.as_str(), s.price, s.report_template.as_deref()), ("US-THY", Some(95_000), Some("Both lobes normal.")));

    // Rooms: with a scan booked it stays; the clinic's last one stays.
    let room =
        catalog::save_room(&db, None, &RoomInput { clinic_id: main.clone(), name: "USG 2".into(), modalities: vec!["ultrasound".into()] }).await.unwrap();
    assert!(catalog::save_room(&db, Some(&room), &RoomInput { name: "USG 2".into(), ..Default::default() }).await.is_err(), "no scans ticked");
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(&mut tx, &NewPatient { name: "Mary".into(), ..Default::default() }, Some(&main), None).await.unwrap();
    let order = NewScanOrder { patient_id: p.id, scans: vec![id.clone()], ..Default::default() };
    let reg = rad::register(&mut tx, &order, &owner, &main, true, 0).await.unwrap();
    tx.commit().await.unwrap();
    let at = rad::slots(&db, &room, &tomorrow(), 20, None).await.unwrap().iter().find(|x| x.label == "11:00").unwrap().starts_at;
    rad::book(&db, &reg.exam_id, &room, at).await.unwrap();
    assert!(catalog::remove_room(&db, &room).await.is_err(), "a scan is booked there");
    for r in rad::rooms(&db).await.unwrap().iter().filter(|r| r.id != room) {
        catalog::remove_room(&db, &r.id).await.unwrap();
    }
    assert_eq!(rad::rooms(&db).await.unwrap().len(), 1);

    catalog::save_scan(&db, Some(&id), &ScanInput { active: false, ..more }).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    assert!(rad::register(&mut tx, &order, &owner, &main, true, 0).await.is_err(), "not in use");
    let _ = std::fs::remove_dir_all(dir);
}
