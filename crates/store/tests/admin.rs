//! Settings for admins: organisation, clinics, departments, rooms, staff, roles. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::admin::{self, Clinic, Department, Grant, Organisation, Room, StaffInput};
use clinicflow_store::repo::{auth, patients, setup};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-admin-{}", clinicflow_domain::new_id()));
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

fn input(name: &str, email: &str, roles: &[(&str, Option<&str>)]) -> StaffInput {
    StaffInput {
        name: name.into(),
        email: email.into(),
        phone: None,
        password: Some("first-pass-1".into()),
        roles: roles.iter().map(|(r, c)| Grant { role: (*r).into(), clinic_id: c.map(String::from) }).collect(),
        default_clinic: None,
        never_signs_in: false,
    }
}

#[tokio::test]
async fn admins_set_up_the_company() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    assert!(all.all && all.company_admin);

    // Organisation: the code can change until patients exist.
    let mut o = admin::organisation(&db).await.unwrap();
    assert_eq!((o.name.as_str(), o.code.as_str(), o.code_locked), ("Care Clinics", "CCL", false));
    o.legal_name = Some("Care Healthcare Pvt Ltd".into());
    o.gstin = Some("32abcde1234f1z5".into());
    o.code = "care".into();
    o.booking_otp = true;
    let o = admin::save_organisation(&db, &o).await.unwrap();
    assert_eq!((o.code.as_str(), o.gstin.as_deref(), o.booking_otp), ("CARE", Some("32ABCDE1234F1Z5"), true));
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(&mut tx, &patients::NewPatient { name: "First".into(), ..Default::default() }, Some(&main), None).await.unwrap();
    tx.commit().await.unwrap();
    assert!(p.mrn.starts_with("CARE-"), "{}", p.mrn);
    let locked = Organisation { code: "NEW".into(), ..admin::organisation(&db).await.unwrap() };
    assert!(locked.code_locked);
    assert!(admin::save_organisation(&db, &locked).await.is_err(), "code is locked once patients exist");

    // Clinics.
    let second = admin::save_clinic(
        &db,
        &all,
        &Clinic {
            code: "ktm".into(),
            name: "Kottakkal".into(),
            city: Some("Kottakkal".into()),
            postal_code: Some("676503".into()),
            open: true,
            call_order: "arrival".into(),
            same_day_until: Some("16:00".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!((second.code.as_str(), second.call_order.as_str(), second.same_day_until.as_deref()), ("KTM", "arrival", Some("16:00")));
    assert!(
        admin::save_clinic(&db, &all, &Clinic { code: "KTM".into(), name: "Again".into(), open: true, ..Default::default() }).await.is_err(),
        "codes are unique"
    );
    assert!(admin::save_clinic(&db, &all, &Clinic { same_day_until: Some("4 pm".into()), ..second.clone() }).await.is_err());
    let renamed = admin::save_clinic(&db, &all, &Clinic { name: "Kottakkal Road".into(), call_order: "booked".into(), same_day_until: None, ..second.clone() })
        .await
        .unwrap();
    assert_eq!((renamed.name.as_str(), renamed.call_order.as_str(), renamed.same_day_until), ("Kottakkal Road", "booked", None));
    assert_eq!((renamed.city.as_deref(), renamed.postal_code.as_deref(), renamed.line1), (Some("Kottakkal"), Some("676503"), None));
    assert_eq!(admin::clinics(&db, &all).await.unwrap().len(), 2);

    // Departments and rooms.
    let general = admin::save_department(
        &db,
        &all,
        &Department { clinic_id: second.id.clone(), code: "gen".into(), name: "General Medicine".into(), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(
        admin::save_department(&db, &all, &Department { clinic_id: second.id.clone(), code: "GEN".into(), name: "Again".into(), ..Default::default() })
            .await
            .is_err()
    );
    let closed = admin::save_department(&db, &all, &Department { status: "inactive".into(), ..general.clone() }).await.unwrap();
    assert_eq!(closed.status, "inactive");
    let room = admin::save_room(
        &db,
        &all,
        &Room {
            clinic_id: second.id.clone(),
            department_id: Some(general.id.clone()),
            name: "Room 1".into(),
            floor: Some("Ground".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        admin::save_room(&db, &all, &Room { clinic_id: main.clone(), department_id: Some(general.id.clone()), name: "X".into(), ..Default::default() })
            .await
            .is_err(),
        "department of another clinic"
    );
    assert_eq!(admin::rooms(&db, &second.id).await.unwrap()[0].id, room.id);
    assert_eq!(admin::clinic(&db, &second.id).await.unwrap().departments, 1);

    // Staff: a receptionist at Main, a clinic admin at Kottakkal.
    let rec = admin::save_staff(&db, &all, &owner, None, &input("Anu", "anu@care.test", &[("receptionist", Some(&main))])).await.unwrap();
    assert_eq!(rec.default_clinic.as_deref(), Some(main.as_str()));
    let (_, u) = auth::login(&db, "anu@care.test", "first-pass-1", "t").await.unwrap();
    assert!(u.permissions.iter().any(|p| p == "payments.collect"));
    assert!(admin::save_staff(&db, &all, &owner, None, &input("Copy", "ANU@care.test", &[("nurse", Some(&main))])).await.is_err(), "email is taken");
    assert!(admin::save_staff(&db, &all, &owner, None, &input("Nobody", "x@care.test", &[])).await.is_err(), "needs a role");
    let ca = admin::save_staff(&db, &all, &owner, None, &input("Riyas", "riyas@care.test", &[("clinic_admin", Some(&second.id))])).await.unwrap();
    let local = admin::scope(&db, &ca.id).await.unwrap();
    assert!(!local.all && local.clinics == vec![second.id.clone()]);
    let seen: Vec<String> = admin::staff(&db, &local).await.unwrap().into_iter().map(|s| s.name).collect();
    assert_eq!(seen, vec!["Riyas".to_string()], "a clinic admin sees their clinic's staff");
    assert!(admin::save_staff(&db, &local, &ca.id, None, &input("N", "n@care.test", &[("nurse", Some(&main))])).await.is_err(), "not their clinic");
    assert!(admin::save_staff(&db, &local, &ca.id, None, &input("N", "n@care.test", &[("nurse", None)])).await.is_err(), "not all clinics");
    assert!(admin::save_staff(&db, &local, &ca.id, None, &input("N", "n@care.test", &[("company_admin", None)])).await.is_err());
    assert!(
        admin::save_clinic(&db, &local, &Clinic { code: "NEW".into(), name: "New".into(), open: true, ..Default::default() }).await.is_err(),
        "only company admins add clinics"
    );
    let nurse = admin::save_staff(&db, &local, &ca.id, None, &input("Nisha", "nisha@care.test", &[("nurse", Some(&second.id))])).await.unwrap();
    // The owner gives Nisha a role at Main too; Riyas changing Nisha keeps that role.
    let both = StaffInput { password: None, ..input("Nisha", "nisha@care.test", &[("nurse", Some(&second.id)), ("receptionist", Some(&main))]) };
    admin::save_staff(&db, &all, &owner, Some(&nurse.id), &both).await.unwrap();
    let by_ca = StaffInput { password: None, phone: Some("+91 98950 22334".into()), ..input("Nisha K", "nisha@care.test", &[("nurse", Some(&second.id))]) };
    let n = admin::save_staff(&db, &local, &ca.id, Some(&nurse.id), &by_ca).await.unwrap();
    assert_eq!(n.roles.len(), 2, "the role at Main is outside Riyas's clinics and stays: {:?}", n.roles);
    assert_eq!(n.name, "Nisha K");

    // Roles: take payments away from receptionists.
    let rec_role = admin::roles(&db).await.unwrap().into_iter().find(|r| r.key == "receptionist").unwrap();
    assert_eq!(rec_role.people, 2);
    let fewer: Vec<String> = rec_role.permissions.iter().filter(|p| *p != "payments.collect").cloned().collect();
    let owner_perms = auth::user_by_id(&db, &owner).await.unwrap().permissions;
    admin::set_role(&db, &all, &owner_perms, "receptionist", &fewer).await.unwrap();
    let (_, u) = auth::login(&db, "anu@care.test", "first-pass-1", "t").await.unwrap();
    assert!(!u.permissions.iter().any(|p| p == "payments.collect"));
    assert!(admin::set_role(&db, &all, &owner_perms, "company_admin", &[]).await.is_err());
    assert!(admin::set_role(&db, &local, &owner_perms, "clinic_admin", &[]).await.is_err(), "only company admins change clinic admins");
    assert!(
        admin::set_role(&db, &all, &["patients.view".into()], "nurse", &["whatsapp.manage".into(), "patients.view".into()]).await.is_err(),
        "can't give what you don't have"
    );

    // Access and passwords.
    admin::set_access(&db, &all, &owner, &rec.id, false).await.unwrap();
    assert!(auth::login(&db, "anu@care.test", "first-pass-1", "t").await.is_err());
    admin::set_access(&db, &all, &owner, &rec.id, true).await.unwrap();
    admin::reset_password(&db, &all, &rec.id, "second-pass-2").await.unwrap();
    assert!(auth::login(&db, "anu@care.test", "second-pass-2", "t").await.is_ok());
    assert!(admin::set_access(&db, &all, &owner, &owner, false).await.is_err(), "not yourself");
    let me = StaffInput { password: None, ..input("Owner", "owner@care.test", &[("receptionist", Some(&main))]) };
    assert!(admin::save_staff(&db, &all, &owner, Some(&owner), &me).await.is_err(), "can't drop your own admin");
    assert!(admin::usage(&db).await.unwrap().staff >= 4);
    let _ = std::fs::remove_dir_all(&dir);
}
