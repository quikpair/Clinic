//! Port step 2: patients (matches, family, documents, merge, archive) and doctors (fees, hours, time off, requests).
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::admin::{self, Grant, StaffInput};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput, Session, TimeOffInput};
use clinicflow_store::repo::patient_record::{self as rec, DocumentInfo, MatchQuery, MergeRequest, NewContact, NewRelation, StoredFile};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::{encounters, setup};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-pd-{}", clinicflow_domain::new_id()));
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

async fn register(db: &Db, p: NewPatient, clinic: &str) -> patients::Patient {
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(&mut tx, &p, Some(clinic), None).await.unwrap();
    tx.commit().await.unwrap();
    p
}

fn person(given: &str, family: Option<&str>, phone: &str, birth: &str, gender: &str) -> NewPatient {
    NewPatient {
        given_name: Some(given.into()),
        family_name: family.map(String::from),
        phone: Some(phone.into()),
        birth_date: Some(birth.into()),
        gender: Some(gender.into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn patients_family_documents_and_merge() {
    let (db, owner, main, dir) = company().await;

    let ahmed = register(&db, person("Ahmed", Some("K"), "98950 22334", "1990-04-03", "male"), &main).await;
    let amina = register(&db, person("Amina", None, "+91 98950 22334", "1993-01-10", "female"), &main).await;

    // Unknown patient: no name is fine when asked for, and shows as "Unknown Patient".
    let mut tx = db.begin().await.unwrap();
    assert!(patients::create(&mut tx, &NewPatient::default(), Some(&main), None).await.is_err(), "a name is needed unless unknown");
    tx.rollback().await.unwrap();
    let unknown = register(&db, NewPatient { unknown: true, ..Default::default() }, &main).await;
    assert_eq!(unknown.name, "Unknown Patient");

    // Everyone on the phone is found; matches give reasons and skip a different gender.
    let on_phone = patients::by_phone(&db, "9895022334").await.unwrap();
    assert_eq!(on_phone.len(), 2);
    let m = rec::matches(
        &db,
        &MatchQuery { phone: Some("98950 22334".into()), given_name: Some("Amina".into()), age: Some(33), gender: Some("female".into()), ..Default::default() },
    )
    .await
    .unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].patient.id, amina.id);
    assert!(m[0].reasons.contains(&"same_phone") && m[0].reasons.contains(&"same_name"));

    // Family: a link between two patients shows from both sides; someone else is just a name and phone.
    rec::add_relation(
        &db,
        &ahmed.id,
        &NewRelation { related_patient_id: Some(amina.id.clone()), relationship: "SPS".into(), is_emergency_contact: true, ..Default::default() },
        Some(&owner),
    )
    .await
    .unwrap();
    assert!(
        rec::add_relation(&db, &ahmed.id, &NewRelation { related_patient_id: Some(amina.id.clone()), relationship: "SPS".into(), ..Default::default() }, None)
            .await
            .is_err(),
        "linked once"
    );
    rec::add_relation(
        &db,
        &ahmed.id,
        &NewRelation { related_name: Some("Khadeeja".into()), related_phone: Some("94470 11223".into()), relationship: "MTH".into(), ..Default::default() },
        None,
    )
    .await
    .unwrap();
    let r = rec::record(&db, &ahmed.id).await.unwrap();
    assert_eq!(r.family.len(), 2);
    let spouse = r.family.iter().find(|f| f.patient_id.as_deref() == Some(&amina.id)).unwrap();
    assert!(spouse.shares_phone && spouse.emergency && spouse.label == "Spouse");
    let back = rec::record(&db, &amina.id).await.unwrap();
    assert_eq!(back.family[0].label, "Spouse");
    let cards = rec::cards(&db, on_phone).await.unwrap();
    assert!(cards.iter().any(|c| c.relation.as_deref() == Some("Spouse of Ahmed K")), "{:?}", cards.iter().map(|c| &c.relation).collect::<Vec<_>>());

    // Contacts: another number also finds the patient.
    rec::add_contact(&db, &ahmed.id, &NewContact { kind: "phone".into(), value: "97470 55555".into(), label: Some("Work".into()) }, None).await.unwrap();
    assert_eq!(patients::by_phone(&db, "9747055555").await.unwrap()[0].id, ahmed.id);

    // Documents: clinical ones only for clinical staff; opening is logged.
    let f = StoredFile {
        id: clinicflow_domain::new_id(),
        disk: "local".into(),
        node: db.device_id().to_owned(),
        path: "t/x.pdf".into(),
        original_name: "x.pdf".into(),
        mime: "application/pdf".into(),
        size: 10,
        checksum: "00".into(),
    };
    let doc = rec::add_document(
        &db,
        &ahmed.id,
        &DocumentInfo { category: "lab_report".into(), title: "Lipid profile".into(), document_date: Some("2026-12-04".into()) },
        &f,
        Some(&main),
        Some(&owner),
    )
    .await
    .unwrap();
    assert_eq!(doc.classification, "clinical");
    assert!(rec::documents(&db, &ahmed.id, false).await.unwrap().is_empty());
    assert!(rec::open_document(&db, &ahmed.id, &doc.id, false, None).await.is_err());
    let (_, path) = rec::open_document(&db, &ahmed.id, &doc.id, true, Some(&owner)).await.unwrap();
    assert_eq!(path, "t/x.pdf");
    assert!(rec::access_log(&db, &ahmed.id).await.unwrap().iter().any(|a| a.detail.as_deref() == Some("Opened Lipid profile")));

    // A duplicate registered with another spelling and a visit; merge it into Ahmed.
    let dup = register(&db, person("Ahamed", None, "98950 22334", "1990-04-03", "male"), &main).await;
    let doc_id: String = sqlx::query_scalar("SELECT id FROM practitioners LIMIT 1").fetch_optional(db.pool()).await.unwrap().unwrap_or_default();
    let doctor = if doc_id.is_empty() {
        let d = doctors::save_doctor(&db, &admin::Scope { all: true, ..Default::default() }, None, &DoctorInput { name: "Anu".into(), ..Default::default() })
            .await
            .unwrap();
        doctors::save_clinic_fee(
            &db,
            &admin::Scope { all: true, ..Default::default() },
            &d.id,
            &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() },
        )
        .await
        .unwrap();
        d.id
    } else {
        doc_id
    };
    let mut tx = db.begin().await.unwrap();
    encounters::check_in(&mut tx, &serde_json::from_value(serde_json::json!({"patient_id": dup.id, "practitioner_id": doctor})).unwrap(), Some(&owner))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let r = rec::record(&db, &ahmed.id).await.unwrap();
    assert!(r.duplicates.iter().any(|d| d.patient.id == dup.id), "offered as a possible duplicate");
    let pv = rec::merge_preview(&db, &ahmed.id, &dup.id).await.unwrap();
    assert_eq!(pv.affected.get("encounters"), Some(&1));
    assert!(pv.differences.iter().any(|d| d.field == "given_name"));
    assert!(
        rec::merge(&db, &MergeRequest { keep_id: ahmed.id.clone(), duplicate_id: dup.id.clone(), choose: Default::default(), reason: " ".into() }, None)
            .await
            .is_err(),
        "a reason is needed"
    );
    let kept = rec::merge(
        &db,
        &MergeRequest { keep_id: ahmed.id.clone(), duplicate_id: dup.id.clone(), choose: Default::default(), reason: "Registered twice".into() },
        Some(&owner),
    )
    .await
    .unwrap();
    assert_eq!(kept.name, "Ahmed K", "the kept record's name by default");
    assert_eq!(rec::visits(&db, &ahmed.id).await.unwrap().len(), 1, "the visit moved");
    assert_eq!(kept.clinics.len(), 1, "one row per clinic");
    // The merged MRN still opens the kept record.
    let via = rec::record(&db, &dup.id).await.unwrap();
    assert_eq!((via.patient.id.as_str(), via.merged_from.as_deref()), (ahmed.id.as_str(), Some(dup.mrn.as_str())));
    assert_eq!(rec::by_number(&db, &dup.mrn).await.unwrap().as_deref(), Some(ahmed.id.as_str()));
    assert!(rec::merge_preview(&db, &ahmed.id, &dup.id).await.is_err(), "already merged");
    assert!(!patients::search(&db, "Ahamed", 10).await.unwrap().iter().any(|p| p.id == dup.id), "merged records are hidden from search");

    // Archive hides from search; reactivate brings it back.
    rec::set_archived(&db, &unknown.id, true, None).await.unwrap();
    assert!(!patients::search(&db, &unknown.mrn, 10).await.unwrap().iter().any(|p| p.id == unknown.id));
    rec::set_archived(&db, &unknown.id, false, None).await.unwrap();
    assert!(patients::search(&db, &unknown.mrn, 10).await.unwrap().iter().any(|p| p.id == unknown.id));

    // Not the same: the pair is no longer offered.
    let twin = register(&db, person("Amina", None, "90000 11111", "1993-01-10", "female"), &main).await;
    assert!(rec::record(&db, &amina.id).await.unwrap().duplicates.iter().any(|d| d.patient.id == twin.id));
    rec::not_duplicate(&db, &amina.id, &twin.id, None).await.unwrap();
    assert!(!rec::record(&db, &amina.id).await.unwrap().duplicates.iter().any(|d| d.patient.id == twin.id));

    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

fn session(day: i64, a: &str, b: &str, mode: &str) -> Session {
    Session {
        weekday: day,
        start_time: a.into(),
        end_time: b.into(),
        booking_mode: mode.into(),
        slot_minutes: 10,
        max_bookings: if mode == "token" { Some(40) } else { None },
    }
}

#[tokio::test]
async fn doctors_hours_and_time_off() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let second = admin::save_clinic(&db, &all, &serde_json::from_value(serde_json::json!({"code": "MJR", "name": "Manjeri"})).unwrap()).await.unwrap();

    // A doctor with their own login.
    let staff = admin::save_staff(
        &db,
        &all,
        &owner,
        None,
        &StaffInput {
            never_signs_in: false,
            name: "Anu Mathew".into(),
            email: "anu@care.test".into(),
            phone: None,
            password: Some("doctor-pass-1".into()),
            roles: vec![Grant { role: "doctor".into(), clinic_id: Some(main.clone()) }],
            default_clinic: None,
        },
    )
    .await
    .unwrap();
    let d = doctors::save_doctor(
        &db,
        &all,
        None,
        &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), user_id: Some(staff.id.clone()), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(
        doctors::save_doctor(&db, &all, None, &DoctorInput { name: "Other".into(), user_id: Some(staff.id.clone()), ..Default::default() }).await.is_err(),
        "one doctor per login"
    );

    // Clinics and fees.
    assert!(doctors::save_hours(&db, &all, &d.id, &main, &[session(1, "09:00", "13:00", "slot")]).await.is_err(), "add the clinic first");
    doctors::save_clinic_fee(
        &db,
        &all,
        &d.id,
        &ClinicFee {
            clinic_id: main.clone(),
            consultation_fee: Some(30_000),
            follow_up_fee: Some(15_000),
            follow_up_days: Some(7),
            is_bookable_online: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let d2 = doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: second.id.clone(), consultation_fee: Some(35_000), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(d2.clinics.len(), 2);
    // Saving again changes the fee, not a new row.
    let d3 =
        doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(32_000), ..Default::default() }).await.unwrap();
    assert_eq!(d3.clinics.iter().find(|c| c.clinic_id == main).unwrap().consultation_fee, Some(32_000));

    // Hours: slot and token sessions; no overlap on a day or across clinics.
    let week = doctors::save_hours(
        &db,
        &all,
        &d.id,
        &main,
        &[session(1, "09:00", "13:00", "slot"), session(1, "17:00", "20:00", "token"), session(3, "09:00", "13:00", "token")],
    )
    .await
    .unwrap();
    assert_eq!(week.len(), 3);
    assert!(doctors::save_hours(&db, &all, &d.id, &main, &[session(1, "09:00", "13:00", "slot"), session(1, "12:00", "14:00", "slot")]).await.is_err());
    let clash = doctors::save_hours(&db, &all, &d.id, &second.id, &[session(1, "12:00", "15:00", "slot")]).await.unwrap_err();
    assert!(clash.to_string().contains("Main"), "{clash}");
    doctors::save_hours(&db, &all, &d.id, &second.id, &[session(1, "14:00", "16:00", "slot")]).await.unwrap();
    // Replacing keeps only what was sent.
    assert_eq!(doctors::save_hours(&db, &all, &d.id, &main, &[session(2, "09:00", "12:00", "slot")]).await.unwrap().len(), 1);

    // Time off added by the desk.
    let off = doctors::add_time_off(
        &db,
        &all,
        &d.id,
        &TimeOffInput {
            kind: "blocked".into(),
            clinic_id: Some(main.clone()),
            from_date: "2099-01-05".into(),
            from_time: Some("09:00".into()),
            to_time: Some("11:00".into()),
            reason: Some("Conference".into()),
            ..Default::default()
        },
        Some(&owner),
    )
    .await
    .unwrap();
    assert_eq!(off.len(), 1);
    assert_eq!(off[0].starts_at, "2099-01-05T09:00");

    // The doctor asks; the desk declines one and approves another, which adds the time off.
    let asked = doctors::ask(
        &db,
        &staff.id,
        &TimeOffInput {
            kind: "leave".into(),
            from_date: "2099-01-02".into(),
            to_date: Some("2099-01-04".into()),
            reason: Some("Family function".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(asked[0].status, "pending");
    assert_eq!(doctors::pending(&db, &all).await.unwrap().len(), 1);
    let approved = doctors::decide(&db, &all, &asked[0].id, true, Some("Cover arranged"), &owner).await.unwrap();
    assert_eq!(approved.status, "approved");
    assert!(doctors::decide(&db, &all, &asked[0].id, false, None, &owner).await.is_err(), "decided once");
    assert_eq!(doctors::time_off(&db, &d.id).await.unwrap().len(), 2);
    let again = doctors::ask(&db, &staff.id, &TimeOffInput { kind: "leave".into(), from_date: "2099-02-01".into(), ..Default::default() }).await.unwrap();
    doctors::withdraw(&db, &staff.id, &again[0].id).await.unwrap();
    assert!(doctors::withdraw(&db, &staff.id, &again[0].id).await.is_err());
    assert!(
        doctors::ask(&db, &owner, &TimeOffInput { kind: "leave".into(), from_date: "2099-02-01".into(), ..Default::default() }).await.is_err(),
        "not a doctor"
    );

    // A clinic admin of the second clinic sees the doctor but can't change the first clinic's hours.
    let manager = admin::save_staff(
        &db,
        &all,
        &owner,
        None,
        &StaffInput {
            never_signs_in: false,
            name: "Riyas".into(),
            email: "riyas@care.test".into(),
            phone: None,
            password: Some("admin-pass-1".into()),
            roles: vec![Grant { role: "clinic_admin".into(), clinic_id: Some(second.id.clone()) }],
            default_clinic: None,
        },
    )
    .await
    .unwrap();
    let mine = admin::scope(&db, &manager.id).await.unwrap();
    assert_eq!(doctors::doctors(&db, &mine).await.unwrap().len(), 1);
    assert!(doctors::save_hours(&db, &mine, &d.id, &main, &[]).await.is_err());
    assert!(
        doctors::add_time_off(&db, &mine, &d.id, &TimeOffInput { kind: "leave".into(), from_date: "2099-03-01".into(), ..Default::default() }, None)
            .await
            .is_err(),
        "all clinics needs both"
    );

    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
