//! Port step 3: bookings — free times, slot and token booking, confirm, check in, cancel (offered to the waitlist),
//! reschedule, cancelling a doctor's morning, booking requests and online booking with a phone code.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::booking::add_days;
use clinicflow_store::repo::bookings::{self as bk, BookInput, BulkInput, Move, OnlineBook, RequestInput, WaitInput};
use clinicflow_store::repo::closures::{self, ClosureInput};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput, Session, TimeOffInput};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::{admin, encounters, patient_messages as pm, reminders, setup};
use clinicflow_store::{Db, today};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-bk-{}", clinicflow_domain::new_id()));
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

async fn register(db: &Db, name: &str, phone: &str, clinic: &str) -> String {
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(&mut tx, &NewPatient { name: name.into(), phone: Some(phone.into()), age: Some(30), ..Default::default() }, Some(clinic), None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    p.id
}

fn sess(day: i64, a: &str, b: &str, mode: &str, minutes: i64, max: Option<i64>) -> Session {
    Session { weekday: day, start_time: a.into(), end_time: b.into(), booking_mode: mode.into(), slot_minutes: minutes, max_bookings: max }
}

#[tokio::test]
async fn booking_desk_waitlist_and_online() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(
        &db,
        &all,
        &d.id,
        &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), is_bookable_online: true, ..Default::default() },
    )
    .await
    .unwrap();
    // Every day: time slots 9–10 (15 min), evening tokens up to 2.
    let week: Vec<Session> = (1..=7).flat_map(|w| [sess(w, "09:00", "10:00", "slot", 15, None), sess(w, "17:00", "23:58", "token", 10, Some(2))]).collect();
    doctors::save_hours(&db, &all, &d.id, &main, &week).await.unwrap();

    let tomorrow = add_days(&today(), 1).unwrap();
    let day = bk::availability(&db, &d.id, &main, &tomorrow).await.unwrap();
    assert_eq!(day.slots.len(), 4);
    assert_eq!(day.tokens[0].left, Some(2));
    assert!(bk::availability(&db, &d.id, &main, "2020-01-01").await.unwrap().slots.is_empty(), "no times on past days");

    let fathima = register(&db, "Fathima", "98950 11111", &main).await;
    let rajan = register(&db, "Rajan M", "98950 22222", &main).await;
    let lakshmi = register(&db, "Lakshmi Devi", "98950 33333", &main).await;
    let book = |patient: &str, time: Option<&str>, session: Option<&str>, date: &str| BookInput {
        patient_id: patient.into(),
        practitioner_id: d.id.clone(),
        clinic_id: main.clone(),
        date: date.into(),
        time: time.map(String::from),
        session: session.map(String::from),
        ..Default::default()
    };

    // Book a slot; the same time again is refused; a double tap with one key books once.
    let a = bk::book(&db, &BookInput { idempotency_key: Some("tap-1".into()), ..book(&fathima, Some("09:15"), None, &tomorrow) }, Some(&owner)).await.unwrap();
    assert_eq!(a.status, "booked");
    assert!(a.appointment_no.starts_with("APT-"));
    let again =
        bk::book(&db, &BookInput { idempotency_key: Some("tap-1".into()), ..book(&fathima, Some("09:15"), None, &tomorrow) }, Some(&owner)).await.unwrap();
    assert_eq!(again.id, a.id);
    assert!(bk::book(&db, &book(&rajan, Some("09:15"), None, &tomorrow), None).await.is_err(), "taken");
    assert!(bk::book(&db, &book(&rajan, Some("09:20"), None, &tomorrow), None).await.is_err(), "not a slot");
    assert!(!bk::availability(&db, &d.id, &main, &tomorrow).await.unwrap().slots[1].free);

    // Tokens: E1, E2, then full.
    let t1 = bk::book(&db, &book(&rajan, None, Some("17:00"), &tomorrow), None).await.unwrap();
    let t2 = bk::book(&db, &book(&lakshmi, None, Some("17:00"), &tomorrow), None).await.unwrap();
    assert_eq!((t1.token.as_deref(), t2.token.as_deref()), (Some("E1"), Some("E2")));
    assert!(bk::book(&db, &book(&fathima, None, Some("17:00"), &tomorrow), None).await.is_err(), "full");

    // Confirm; a later day cannot be checked in or be a no-show.
    let a = bk::mark(&db, &a.id, "confirmed", None).await.unwrap();
    assert_eq!(a.status, "confirmed");
    assert!(bk::check_in(&db, &a.id, None).await.is_err());
    assert!(bk::mark(&db, &a.id, "no_show", None).await.is_err());

    // Waitlist: Rajan waits for tomorrow morning; cancelling 9:15 offers it to him.
    let w = bk::add_waiting(
        &db,
        &WaitInput {
            clinic_id: main.clone(),
            practitioner_id: Some(d.id.clone()),
            patient_id: rajan.clone(),
            from_date: tomorrow.clone(),
            to_date: None,
            time: Some("morning".into()),
            notes: None,
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(w.status, "waiting");
    assert!(bk::cancel(&db, &a.id, " ", None).await.is_err(), "a reason is needed");
    let c = bk::cancel(&db, &a.id, "Patient asked to cancel", None).await.unwrap();
    assert_eq!(c.status, "cancelled");
    let w = bk::waitlist(&db, Some(&main)).await.unwrap().remove(0);
    assert_eq!((w.status.as_str(), w.offered_starts_at.as_deref()), ("offered", Some(format!("{tomorrow}T09:15").as_str())));
    let r = bk::book(&db, &BookInput { waitlist_id: Some(w.id.clone()), ..book(&rajan, Some("09:15"), None, &tomorrow) }, None).await.unwrap();
    assert!(bk::waitlist(&db, Some(&main)).await.unwrap().is_empty(), "booked from the waitlist");

    // Reschedule: the old booking is "rescheduled" and the month's count does not grow.
    let before = bk::summary(&db, Some(&main)).await.unwrap().this_month;
    let moved = bk::reschedule(&db, &r.id, &Move { date: tomorrow.clone(), time: Some("09:45".into()), ..Default::default() }, None).await.unwrap();
    assert_eq!(moved.starts_at, format!("{tomorrow}T09:45"));
    assert_eq!(bk::get(&db, &r.id).await.unwrap().status, "rescheduled");
    assert_eq!(bk::summary(&db, Some(&main)).await.unwrap().this_month, before);
    assert_eq!(bk::history_of(&db, &r.id).await.unwrap().len(), 2);

    // Cancel the doctor's evening and stop new bookings then.
    let bulk = BulkInput {
        practitioner_id: d.id.clone(),
        clinic_id: main.clone(),
        date: tomorrow.clone(),
        part: "evening".into(),
        reason: String::new(),
        block: true,
    };
    assert_eq!(bk::bulk_preview(&db, &bulk).await.unwrap().cancel.len(), 2);
    assert!(bk::bulk_cancel(&db, &bulk, None).await.is_err(), "reason needed");
    let done = bk::bulk_cancel(&db, &BulkInput { reason: "Doctor called for an emergency".into(), ..bulk }, None).await.unwrap();
    assert_eq!(done.cancelled.len(), 2);
    assert!(!bk::availability(&db, &d.id, &main, &tomorrow).await.unwrap().tokens[0].open, "evening blocked");
    // The patients of the cancelled bookings are told.
    let told = pm::log(&db, None, 200).await.unwrap().into_iter().filter(|m| m.event == "appointment.cancelled").count();
    assert_eq!(told, 3, "one cancelled alone, two with the evening");

    // The clinic closes for a day: no free times, its bookings are cancelled and told, or kept when staff will move them.
    let off = add_days(&today(), 3).unwrap();
    bk::book(&db, &book(&rajan, Some("09:15"), None, &off), None).await.unwrap();
    bk::book(&db, &book(&fathima, None, Some("17:00"), &off), None).await.unwrap();
    let day = |cancel: bool| ClosureInput { from_date: off.clone(), reason: "Onam".into(), cancel, ..Default::default() };
    assert_eq!(closures::preview(&db, &main, &day(true)).await.unwrap().len(), 2);
    let morning = ClosureInput { from_time: "09:00".into(), to_time: "12:00".into(), ..day(true) };
    assert_eq!(closures::preview(&db, &main, &morning).await.unwrap().len(), 1, "part of a day");
    assert!(closures::add(&db, &main, &ClosureInput { reason: " ".into(), ..day(true) }, &owner).await.is_err(), "a reason is needed");
    assert!(closures::add(&db, &main, &ClosureInput { from_date: add_days(&today(), -1).unwrap(), ..day(true) }, &owner).await.is_err(), "over");
    assert!(closures::add(&db, &main, &ClosureInput { to_date: tomorrow.clone(), ..day(true) }, &owner).await.is_err(), "ends before it starts");
    let kept = closures::add(&db, &main, &day(false), &owner).await.unwrap();
    assert_eq!(kept.cancelled_count, 0);
    assert_eq!(bk::day_list(&db, Some(&main), &off, None).await.unwrap().iter().filter(|a| a.status == "booked").count(), 2);
    assert!(closures::add(&db, &main, &morning, &owner).await.is_err(), "already closed then");
    let a = bk::availability(&db, &d.id, &main, &off).await.unwrap();
    assert_eq!((a.free, a.closed.as_deref()), (0, Some("Onam")));
    assert!(bk::book(&db, &book(&lakshmi, Some("09:45"), None, &off), None).await.is_err());
    closures::remove(&db, &main, &kept.id).await.unwrap();
    assert!(bk::availability(&db, &d.id, &main, &off).await.unwrap().free > 0, "open again");
    assert_eq!(closures::add(&db, &main, &day(true), &owner).await.unwrap().cancelled_count, 2);
    let gone = bk::day_list(&db, Some(&main), &off, None).await.unwrap();
    assert!(gone.iter().all(|a| a.status == "cancelled" && a.cancellation_reason.as_deref() == Some("Clinic closed: Onam")));
    let told = pm::log(&db, None, 200).await.unwrap().into_iter().filter(|m| m.event == "appointment.cancelled").count();
    assert_eq!(told, 5);
    assert_eq!(closures::list(&db, &main).await.unwrap().len(), 1);

    // Leave on the day after closes all its times.
    let after = add_days(&today(), 2).unwrap();
    doctors::add_time_off(&db, &all, &d.id, &TimeOffInput { kind: "leave".into(), clinic_id: None, from_date: after.clone(), ..Default::default() }, None)
        .await
        .unwrap();
    assert_eq!(bk::availability(&db, &d.id, &main, &after).await.unwrap().free, 0);

    // Today: book the evening token and check in → a visit with a queue token.
    let now_token = bk::book(&db, &book(&lakshmi, None, Some("17:00"), &today()), None).await;
    if let Ok(t) = now_token {
        let (a, e) = bk::check_in(&db, &t.id, None).await.unwrap();
        assert_eq!(a.status, "checked_in");
        assert_eq!(a.encounter_id.as_deref(), Some(e.id.as_str()));
        assert!(e.token.is_some());
        assert!(bk::check_in(&db, &t.id, None).await.is_err(), "once");
    }

    // A booking request: declined once handled cannot be handled again.
    let req = bk::ask(
        &db,
        &RequestInput {
            clinic_id: main.clone(),
            practitioner_id: d.id.clone(),
            patient_id: fathima.clone(),
            preferred_date: tomorrow.clone(),
            period: Some("morning".into()),
            ..Default::default()
        },
        "reception",
    )
    .await
    .unwrap();
    assert_eq!(bk::summary(&db, Some(&main)).await.unwrap().requests, 1);
    bk::decline(&db, &req, "No time that day", None).await.unwrap();
    assert!(bk::decline(&db, &req, "again", None).await.is_err());

    // Online: a code, a wrong try, then booking for someone new on the phone.
    bk::otp_send(&db, "98950 44444", "481516").await.unwrap();
    assert!(bk::otp_verify(&db, "98950 44444", "000000").await.is_err());
    let phone = bk::otp_verify(&db, "98950 44444", "481516").await.unwrap();
    assert!(bk::otp_verify(&db, "98950 44444", "481516").await.is_err(), "used once");
    let o = bk::book_online(
        &db,
        &phone,
        &OnlineBook {
            practitioner_id: d.id.clone(),
            clinic_id: main.clone(),
            date: tomorrow.clone(),
            time: Some("09:00".into()),
            name: Some("Sara".into()),
            age: Some(9),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!((o.source.as_str(), o.patient_name.as_str()), ("public_web", "Sara"));
    assert!(bk::cancel_online(&db, "+919800000000", &o.id).await.is_err(), "someone else's booking");
    assert_eq!(bk::cancel_online(&db, &phone, &o.id).await.unwrap().status, "cancelled");
    assert_eq!(bk::online_doctors(&db).await.unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(dir);
}

/// Port step 8b: reminders a day and 2 hours before a booking and 2 days before a planned return visit, once each.
#[tokio::test]
async fn reminders_once_each() {
    const HOUR: i64 = 3_600_000;
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();
    let week: Vec<Session> = (1..=7).map(|w| sess(w, "09:00", "10:00", "slot", 15, None)).collect();
    doctors::save_hours(&db, &all, &d.id, &main, &week).await.unwrap();
    let day = add_days(&today(), 3).unwrap();
    let midnight = clinicflow_store::day_ms(&day);
    let fathima = register(&db, "Fathima", "98950 11111", &main).await;
    let rajan = register(&db, "Rajan M", "98950 22222", &main).await;
    let lakshmi = register(&db, "Lakshmi Devi", "98950 33333", &main).await;
    let book = |patient: &str, time: &str| BookInput {
        patient_id: patient.into(),
        practitioner_id: d.id.clone(),
        clinic_id: main.clone(),
        date: day.clone(),
        time: Some(time.into()),
        ..Default::default()
    };
    bk::book(&db, &book(&fathima, "09:00"), None).await.unwrap();
    let gone = bk::book(&db, &book(&rajan, "09:15"), None).await.unwrap();
    bk::cancel(&db, &gone.id, "Patient asked", None).await.unwrap();
    // Return visits due that day: Fathima already has a booking, Lakshmi does not.
    let mut tx = db.begin().await.unwrap();
    for p in [&fathima, &lakshmi] {
        let q = db.sql(
            "INSERT INTO follow_ups (id, clinic_id, patient_id, practitioner_id, due_date, status, created_at, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, 'pending', 0, 1, 0, 'test')",
        );
        sqlx::query(&q).bind(clinicflow_domain::new_id()).bind(&main).bind(p).bind(&d.id).bind(&day).execute(tx.conn()).await.unwrap();
    }
    tx.commit().await.unwrap();

    let count = async |event: &str, patient: &str| pm::log(&db, Some(patient), 50).await.unwrap().iter().filter(|m| m.event == event).count();
    // Two days before, at night: nothing. In the morning: Lakshmi's return visit only.
    reminders::sweep(&db, midnight - 46 * HOUR).await.unwrap();
    assert_eq!(count("followup.reminder", &lakshmi).await, 0);
    reminders::sweep(&db, midnight - 38 * HOUR).await.unwrap();
    assert_eq!(count("followup.reminder", &lakshmi).await, 1);
    assert_eq!(count("followup.reminder", &fathima).await, 0, "already has a visit coming up");
    assert_eq!(count("appointment.reminder", &fathima).await, 0, "more than a day away");
    // The day before (10:00, and again), then two hours before.
    reminders::sweep(&db, midnight - 14 * HOUR).await.unwrap();
    reminders::sweep(&db, midnight - 13 * HOUR).await.unwrap();
    assert_eq!(count("appointment.reminder", &fathima).await, 1);
    reminders::sweep(&db, midnight + 7 * HOUR).await.unwrap();
    reminders::sweep(&db, midnight + 8 * HOUR).await.unwrap();
    assert_eq!(count("appointment.reminder", &fathima).await, 2);
    assert_eq!(count("appointment.reminder", &rajan).await, 0, "cancelled");
    assert_eq!(count("followup.reminder", &lakshmi).await, 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// Port step 3c: patients who never came become no-shows by themselves.
#[tokio::test]
async fn no_shows_by_themselves() {
    const HOUR: i64 = 3_600_000;
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();
    let week: Vec<Session> = (1..=7).flat_map(|w| [sess(w, "09:00", "10:00", "slot", 15, None), sess(w, "11:00", "16:00", "token", 10, Some(20))]).collect();
    doctors::save_hours(&db, &all, &d.id, &main, &week).await.unwrap();
    let day = add_days(&today(), 1).unwrap();
    let midnight = clinicflow_store::day_ms(&day);
    let mut ids = vec![];
    for (name, phone, time) in [
        ("Fathima", "98950 11111", Some("09:00")),
        ("Rajan M", "98950 22222", Some("09:15")),
        ("Lakshmi Devi", "98950 33333", None),
        ("Sara", "98950 44444", Some("09:30")),
    ] {
        let p = register(&db, name, phone, &main).await;
        let b = BookInput {
            patient_id: p.clone(),
            practitioner_id: d.id.clone(),
            clinic_id: main.clone(),
            date: day.clone(),
            time: time.map(Into::into),
            session: time.is_none().then(|| "11:00".into()),
            ..Default::default()
        };
        ids.push((bk::book(&db, &b, None).await.unwrap().id, p));
    }
    let status = async |i: usize| bk::get(&db, &ids[i].0).await.unwrap().status;
    // Sara came as a walk-in that day; her booking was never checked in.
    let mut tx = db.begin().await.unwrap();
    let c = encounters::CheckIn {
        patient_id: ids[3].1.clone(),
        practitioner_id: d.id.clone(),
        clinic_id: Some(main.clone()),
        reason: String::new(),
        pay_first: false,
        charges: vec![],
        follow_up: false,
    };
    let e = encounters::check_in(&mut tx, &c, None).await.unwrap();
    sqlx::query(&db.sql("UPDATE encounters SET visit_date = ? WHERE id = ?")).bind(&day).bind(&e.id).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();

    assert_eq!(bk::mark_missed(&db, midnight + 11 * HOUR).await.unwrap(), 0, "2 hours are not over");
    // A clinic PC that was last seen at 10:00 may have checked them in since.
    let node = "INSERT INTO sync_nodes (id, code, name, device_id, token_hash, status, created_at, last_seen_at) VALUES ('n1', 'S1', 'Desk', 'dev-1', 'x', 'active', 0, ?)";
    sqlx::query(&db.sql(node)).bind(midnight + 10 * HOUR).execute(db.pool()).await.unwrap();
    assert_eq!(bk::mark_missed(&db, midnight + 13 * HOUR).await.unwrap(), 0, "the PC is offline");
    sqlx::query(&db.sql("UPDATE sync_nodes SET last_seen_at = ?")).bind(midnight + 13 * HOUR + HOUR / 2).execute(db.pool()).await.unwrap();
    // 13:30: both morning times are missed; Lakshmi's token session runs until 16:00.
    assert_eq!(bk::mark_missed(&db, midnight + 13 * HOUR + HOUR / 2).await.unwrap(), 2);
    assert_eq!(
        (status(0).await.as_str(), status(1).await.as_str(), status(2).await.as_str(), status(3).await.as_str()),
        ("no_show", "no_show", "booked", "booked")
    );
    let h = bk::history_of(&db, &ids[0].0).await.unwrap();
    assert_eq!(h.last().unwrap().reason.as_deref(), Some("Not checked in"));
    // The PC never came back: three days are enough.
    assert_eq!(bk::mark_missed(&db, midnight + 40 * HOUR).await.unwrap(), 0);
    assert_eq!(bk::mark_missed(&db, midnight + 90 * HOUR).await.unwrap(), 1);
    assert_eq!(status(2).await, "no_show");

    // Late, but the same day: checked in all the same.
    let moved =
        sqlx::query(&db.sql("UPDATE appointments SET starts_at = ? WHERE id = ?")).bind(format!("{}T00:05", today())).bind(&ids[1].0).execute(db.pool()).await;
    assert_eq!(moved.unwrap().rows_affected(), 1);
    assert_eq!(bk::check_in(&db, &ids[1].0, None).await.unwrap().0.status, "checked_in");
    assert!(bk::check_in(&db, &ids[0].0, None).await.is_err(), "not on another day");
    let _ = std::fs::remove_dir_all(dir);
}
