//! Port step 4: the queue (Call next, Recall, Not here, Urgent, Cancel token, doctor status, waiting time) and TVs and
//! kiosks paired with a 6-digit code. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput};
use clinicflow_store::repo::encounters::{self, CheckIn, Finish};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::queue::{self as q, DoctorStatus, KioskRules, NewDevice, WalkIn};
use clinicflow_store::repo::{admin, setup};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-q-{}", clinicflow_domain::new_id()));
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

async fn arrive(db: &Db, name: &str, doctor: &str, clinic: &str) -> encounters::EncounterRow {
    arrive_as(db, name, doctor, clinic, false).await
}

async fn arrive_as(db: &Db, name: &str, doctor: &str, clinic: &str, pay_first: bool) -> encounters::EncounterRow {
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(
        &mut tx,
        &NewPatient { name: name.into(), phone: Some("98950 44444".into()), age: Some(40), ..Default::default() },
        Some(clinic),
        None,
    )
    .await
    .unwrap();
    let e = encounters::check_in(
        &mut tx,
        &CheckIn {
            patient_id: p.id,
            practitioner_id: doctor.into(),
            clinic_id: Some(clinic.into()),
            reason: String::new(),
            pay_first,
            charges: vec![],
            follow_up: false,
        },
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    e
}

#[tokio::test]
async fn queue_calls_and_devices() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();

    let a = arrive(&db, "Fathima", &d.id, &main).await;
    let b = arrive(&db, "Rajan M", &d.id, &main).await;
    let c = arrive(&db, "Yusuf", &d.id, &main).await;
    let board = q::board(&db, Some(&main), &[]).await.unwrap();
    assert_eq!(board.len(), 1);
    let qid = board[0].queue_id.clone();
    assert_eq!(board[0].waiting.len(), 3);
    assert_eq!(board[0].wait_minutes, 3 * q::DEFAULT_MINUTES);

    // Urgent goes first.
    let yusuf = board[0].waiting[2].clone();
    assert_eq!(yusuf.encounter_id.as_deref(), Some(c.id.as_str()));
    q::set_urgent(&db, &yusuf.id, true).await.unwrap();
    let now = q::call_next(&db, &qid, None).await.unwrap();
    assert_eq!(now.now.as_ref().unwrap().id, yusuf.id);
    assert_eq!(now.waiting.len(), 2);
    assert!(q::call_next(&db, &qid, None).await.is_err(), "the called patient first");

    // Not here: back to the end once, then absent.
    q::not_here(&db, &yusuf.id).await.unwrap();
    let after = q::one(&db, &qid).await.unwrap();
    assert!(after.now.is_none());
    assert_eq!(after.waiting.last().unwrap().id, yusuf.id, "to the end, no longer urgent");
    let order: Vec<String> = q::one(&db, &qid).await.unwrap().waiting.iter().map(|t| t.encounter_id.clone().unwrap()).collect();
    assert_eq!(order, vec![a.id.clone(), b.id.clone(), c.id.clone()]);

    // Fathima is called, recalled, goes in, finishes.
    let f = q::call_next(&db, &qid, None).await.unwrap().now.unwrap();
    assert_eq!(f.encounter_id.as_deref(), Some(a.id.as_str()));
    assert_eq!(q::recall(&db, &f.id, None).await.unwrap().called_count, 2);
    assert_eq!(q::start(&db, &f.id, None).await.unwrap().status, "in_consultation");
    let mut tx = db.begin().await.unwrap();
    encounters::finish(&mut tx, &a.id, &Finish { charges: vec![], medicines: vec![] }, None).await.unwrap();
    tx.commit().await.unwrap();

    // Rajan leaves: cancel his token (and visit). Yusuf is not here a second time: absent.
    let r = q::one(&db, &qid).await.unwrap().waiting[0].clone();
    q::cancel(&db, &r.id, "Left", None).await.unwrap();
    let y = q::call_next(&db, &qid, None).await.unwrap().now.unwrap();
    assert_eq!(y.id, yusuf.id);
    assert_eq!(q::not_here(&db, &yusuf.id).await.unwrap().status, "absent");
    let empty = q::one(&db, &qid).await.unwrap();
    assert!(empty.now.is_none() && empty.waiting.is_empty() && empty.done == 1);

    // Doctor status: running late adds to the wait; a reason is needed for minutes.
    assert!(q::set_doctor_status(&db, &qid, &DoctorStatus { status: "late".into(), delay_minutes: None, note: None }).await.is_err());
    let late = q::set_doctor_status(&db, &qid, &DoctorStatus { status: "late".into(), delay_minutes: Some(20), note: None }).await.unwrap();
    assert_eq!((late.doctor_status.as_str(), late.delay_minutes), ("late", Some(20)));
    let e = arrive(&db, "Sara", &d.id, &main).await;
    let place = q::place_of(&db, &e.id).await.unwrap();
    assert_eq!((place.ahead, place.wait_minutes), (0, 20));

    // Paying first at billing: not in the line (not called, not on the TV) until paid.
    arrive_as(&db, "Meera", &d.id, &main, true).await;
    let q2 = q::one(&db, &qid).await.unwrap();
    assert_eq!((q2.waiting.len(), q2.pay_first), (1, 1));

    // TV: paired with its code once; it sees tokens, never names.
    let (tv, code) =
        q::add_device(&db, &NewDevice { clinic_id: main.clone(), kind: "tv".into(), name: "Waiting room TV".into(), doctors: vec![] }, "123456", None)
            .await
            .unwrap();
    assert_eq!(tv.status, "pending");
    assert!(q::pair(&db, "654321", "secret-1").await.is_err());
    let paired = q::pair(&db, &code, "secret-1").await.unwrap();
    assert_eq!(paired.status, "active");
    assert!(q::pair(&db, &code, "secret-2").await.is_err(), "a code works once");
    let seen = q::device_by_secret(&db, "secret-1").await.unwrap();
    let cols = q::tv(&db, &seen).await.unwrap();
    assert_eq!(cols[0].waiting, 1);
    assert!(!serde_json::to_string(&cols).unwrap().contains("Sara"));
    // The running text: one line, spaces tidied, 200 letters at most, empty takes it away.
    let say = |t: &str| q::TvRules { doctors: vec![], ticker: Some(t.into()) };
    q::set_tv_rules(&db, &tv.id, &say("  Lab opens\n at 7:00 ")).await.unwrap();
    assert_eq!(q::device_by_secret(&db, "secret-1").await.unwrap().tv_rules().ticker.as_deref(), Some("Lab opens at 7:00"));
    assert!(q::set_tv_rules(&db, &tv.id, &say(&"a".repeat(201))).await.is_err());
    assert_eq!(q::set_tv_rules(&db, &tv.id, &say(" ")).await.unwrap().tv_rules(), q::TvRules::default());
    // A new code unpairs; removing stops it at once.
    q::new_code(&db, &tv.id, "222222").await.unwrap();
    assert!(q::device_by_secret(&db, "secret-1").await.is_err());
    q::pair(&db, "222222", "secret-3").await.unwrap();
    q::remove_device(&db, &tv.id).await.unwrap();
    assert!(q::device_by_secret(&db, "secret-3").await.is_err());
    assert!(q::devices(&db, None).await.unwrap().is_empty());
    assert!(q::add_device(&db, &NewDevice { clinic_id: main.clone(), kind: "phone".into(), name: "x".into(), doctors: vec![] }, "1", None).await.is_err());

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn walk_ins_at_the_kiosk() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let doctor = async |name: &str| {
        let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: name.into(), ..Default::default() }).await.unwrap();
        doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();
        d.id
    };
    let (anu, ravi) = (doctor("Anu Mathew").await, doctor("Ravi").await);
    let (k, code) =
        q::add_device(&db, &NewDevice { clinic_id: main.clone(), kind: "kiosk".into(), name: "Door".into(), doctors: vec![] }, "123456", None).await.unwrap();
    q::pair(&db, &code, "s").await.unwrap();
    let phone = "+919895044444";
    let known = arrive(&db, "Fathima Beevi", &anu, &main).await;
    let me = WalkIn { practitioner_id: anu.clone(), patient_id: Some(known.patient_id.clone()), ..Default::default() };
    let new = WalkIn { practitioner_id: anu.clone(), name: "Yusuf Ali".into(), age: Some(8), gender: Some("male".into()), ..Default::default() };

    // Off until Settings turns it on.
    let k = q::device(&db, &k.id).await.unwrap();
    assert!(!k.rules().walk_ins && k.rules().slips);
    assert!(q::walk_in(&db, &k, phone, &me).await.is_err());
    let rules = KioskRules { walk_ins: true, register: false, slips: true, doctors: vec![anu.clone()] };
    let k = q::set_kiosk_rules(&db, &k.id, &rules).await.unwrap();
    assert!(q::set_tv_rules(&db, &k.id, &q::TvRules::default()).await.is_err(), "not a TV");
    let choices = q::kiosk_doctors(&db, &k).await.unwrap();
    assert_eq!(choices.iter().map(|d| (d.id.as_str(), d.fee, d.waiting)).collect::<Vec<_>>(), [(anu.as_str(), Some(30_000), 1)]);

    // Pressing again gives the visit they have, not a second token.
    assert_eq!(q::walk_in(&db, &k, phone, &me).await.unwrap().id, known.id);
    assert!(q::walk_in(&db, &k, phone, &WalkIn { practitioner_id: ravi.clone(), ..me.clone() }).await.is_err(), "not a doctor of this kiosk");
    assert!(q::walk_in(&db, &k, "+919800000000", &me).await.is_err(), "not on this number");
    assert!(q::walk_in(&db, &k, phone, &new).await.is_err(), "registering is off");

    let k = q::set_kiosk_rules(&db, &k.id, &KioskRules { register: true, ..rules }).await.unwrap();
    assert!(q::walk_in(&db, &k, phone, &WalkIn { gender: None, ..new.clone() }).await.is_err());
    let e = q::walk_in(&db, &k, phone, &new).await.unwrap();
    assert_eq!(q::place_of(&db, &e.id).await.unwrap().ahead, 1);
    assert_eq!(q::walk_in(&db, &k, phone, &WalkIn { name: "yusuf ali".into(), ..new }).await.unwrap().id, e.id, "the same person again");
    assert_eq!(patients::by_phone(&db, phone).await.unwrap().len(), 2);
    assert_eq!(q::private_name("Fathima Beevi"), "Fathima B.");
    let _ = std::fs::remove_dir_all(dir);
}
