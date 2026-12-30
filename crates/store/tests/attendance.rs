//! Attendance (doc 13): inside and outside the place, whose clinic, nights, two sessions a day, a forgotten check-out,
//! corrections, and who may decide. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::attendance::{HOUR, MINUTE, Part, Review, Rules, Source, Status};
use clinicflow_domain::booking::{add_days, minutes, weekday};
use clinicflow_store::repo::admin::{self, Grant, Scope, StaffInput};
use clinicflow_store::repo::attendance::{self as att, AddTime, ClinicPlace, Decision, Fix, Press, ShiftInput, StaffShiftInput};
use clinicflow_store::repo::auth;
use clinicflow_store::repo::demo;
use clinicflow_store::{Db, StoreError, day_ms, now_ms, today};

const LAT: f64 = 11.2588;
const LNG: f64 = 75.7804;

struct T {
    db: Db,
    dir: std::path::PathBuf,
    clinic: String,
    all: Scope,
    /// A Wednesday three weeks ago: a plain working day.
    day: String,
}

/// So many metres north of the clinic.
fn fix(m: f64) -> Fix {
    Fix { lat: LAT + m / 111_195.08, lng: LNG, accuracy: 12.0, age_s: 1, device: "phone-1".into() }
}

impl T {
    async fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("cf-{name}-{}", clinicflow_domain::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::connect(&clinicflow_store::testing::database_url(&dir, "t").await.unwrap(), "test").await.unwrap();
        db.migrate_tenant().await.unwrap();
        demo::seed(&db).await.unwrap();
        let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY id LIMIT 1").fetch_one(db.pool()).await.unwrap();
        let all = Scope { all: true, clinics: vec![], company_admin: true };
        let day = (18..25).map(|n| add_days(&today(), -n).unwrap()).find(|d| weekday(d) == Some(3)).unwrap();
        let t = T { db, dir, clinic, all, day };
        let place = ClinicPlace { on: true, lat: Some(LAT), lng: Some(LNG), radius_m: 100 };
        att::save_place(&t.db, &t.all, &t.clinic, &place, t.at("00:00") - 30 * 24 * HOUR).await.unwrap();
        t
    }
    async fn user(&self, email: &str) -> String {
        sqlx::query_scalar(&self.db.sql("SELECT id FROM users WHERE email = ?")).bind(email).fetch_one(self.db.pool()).await.unwrap()
    }
    /// A time on the day; "+08:00" is the next morning.
    fn at(&self, t: &str) -> i64 {
        let (next, t) = t.strip_prefix('+').map(|t| (24 * HOUR, t)).unwrap_or((0, t));
        day_ms(&self.day) + next + minutes(t) * MINUTE
    }
    async fn shift(&self, user: &str, parts: &[(&str, &str)]) -> String {
        let parts = parts.iter().map(|(a, b)| Part { start: minutes(a), end: minutes(b) }).collect();
        let id = att::save_shift(&self.db, &ShiftInput { id: String::new(), name: "Test".into(), parts }).await.unwrap();
        let s = StaffShiftInput { shift_id: Some(id.clone()), off_days: "7".into(), checks_in: true };
        att::set_staff_shift(&self.db, &self.all, user, &s, self.at("00:00") - 10 * 24 * HOUR).await.unwrap();
        id
    }
    async fn press(&self, user: &str, what: Press, t: &str) -> att::Answer {
        att::press(&self.db, user, what, &Fix { device: format!("phone of {user}"), ..fix(20.0) }, self.at(t)).await.unwrap()
    }
    async fn info(&self, user: &str) -> att::DayInfo {
        att::day_page(&self.db, None, user, &self.day, now_ms()).await.unwrap().info
    }
    async fn told(&self, user: &str, kind: &str) -> i64 {
        let q = self.db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM app_notifications WHERE user_id = ? AND type = ?");
        sqlx::query_scalar(&q).bind(user).bind(kind).fetch_one(self.db.pool()).await.unwrap()
    }
    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(&self.db.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {sql}"))).fetch_one(self.db.pool()).await.unwrap()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn only_inside_and_only_their_clinic() {
    let t = T::new("att-place").await;
    let nurse = t.user("nurse@demo").await;
    let now = t.at("08:56");
    let go = async |f: Fix| att::press(&t.db, &nurse, Press::In, &f, now).await;

    // Outside, not exact enough, old, and no place at all.
    let a = go(fix(340.0)).await.unwrap();
    assert_eq!((a.ok, a.why, a.distance_m, a.radius_m, a.clinic.as_str()), (false, Some("outside"), 340, 100, "Al Shifa Clinic"));
    assert_eq!(go(fix(102.0)).await.unwrap().why, Some("outside"));
    assert_eq!(go(Fix { accuracy: 450.0, ..fix(0.0) }).await.unwrap().why, Some("weak"));
    assert_eq!(go(Fix { accuracy: 0.0, ..fix(0.0) }).await.unwrap().why, Some("weak"), "no accuracy proves nothing");
    for wrong in [Fix { age_s: 61, ..fix(0.0) }, Fix { age_s: -5, ..fix(0.0) }, Fix { lat: 0.0, lng: 0.0, ..fix(0.0) }, Fix { lat: f64::NAN, ..fix(0.0) }] {
        assert!(matches!(go(wrong).await, Err(StoreError::Invalid(_))));
    }
    assert_eq!(t.count("attendance_refusals").await, 4, "refused tries are kept");
    assert_eq!(t.count("attendance_punches").await, 0);

    // Another clinic's place is not theirs, until they work there too.
    let far = clinicflow_domain::new_id();
    let mut tx = t.db.begin().await.unwrap();
    let q = tx.sql("INSERT INTO clinics (id, code, name, timezone, status, created_at, version, updated_at, updated_by_device) VALUES (?, 'KKD', 'Second Clinic', 'Asia/Kolkata', 'active', 1, 1, 1, 'test')");
    sqlx::query(&q).bind(&far).execute(&mut *tx.tx).await.unwrap();
    tx.commit().await.unwrap();
    let there = ClinicPlace { on: true, lat: Some(LAT + 0.05), lng: Some(LNG), radius_m: 100 };
    att::save_place(&t.db, &t.all, &far, &there, now).await.unwrap();
    let at_far = || Fix { lat: LAT + 0.05, ..fix(0.0) };
    let a = go(at_far()).await.unwrap();
    assert_eq!((a.why, a.clinic.as_str()), (Some("outside"), "Al Shifa Clinic"));
    let q = t.db.sql("INSERT INTO user_clinics (user_id, clinic_id, is_default, version, updated_at, updated_by_device) VALUES (?, ?, 0, 1, 1, 'test')");
    sqlx::query(&q).bind(&nurse).bind(&far).execute(t.db.pool()).await.unwrap();
    assert_eq!(go(at_far()).await.unwrap().clinic, "Second Clinic");

    // One open check-in over all clinics.
    let Err(StoreError::Conflict(m)) = go(fix(0.0)).await else { panic!("in twice") };
    assert_eq!(m, "You are already checked in since 08:56");

    // Doctors only when they are asked to.
    let doctor = t.user("doctor@demo").await;
    assert!(att::press(&t.db, &doctor, Press::In, &fix(0.0), now).await.is_err());
    att::save_rules(&t.db, &Rules { doctors: true, ..Rules::default() }).await.unwrap();
    assert!(att::press(&t.db, &doctor, Press::In, &fix(0.0), now).await.unwrap().ok);

    // The exact point is on the row, never in the change log, and goes after 90 days; the distance stays.
    assert_eq!(t.count("attendance_punches WHERE lat_e7 IS NOT NULL").await, 2);
    assert_eq!(t.count("change_log WHERE table_name LIKE 'attendance%' AND data LIKE '%lat_e7%'").await, 0);
    att::sweep(&t.db, now + 91 * 24 * HOUR).await.unwrap();
    assert_eq!(t.count("attendance_punches WHERE lat_e7 IS NOT NULL OR lng_e7 IS NOT NULL").await, 0);
    assert_eq!(t.count("attendance_punches WHERE distance_m IS NOT NULL").await, 2);
}

#[tokio::test]
async fn the_place_must_be_right() {
    let t = T::new("att-settings").await;
    let ok = ClinicPlace { on: true, lat: Some(LAT), lng: Some(LNG), radius_m: 100 };
    for wrong in [
        ClinicPlace { lat: None, lng: None, ..ok.clone() },
        ClinicPlace { lng: None, ..ok.clone() },
        ClinicPlace { lat: Some(95.0), ..ok.clone() },
        ClinicPlace { radius_m: 49, ..ok.clone() },
        ClinicPlace { radius_m: 1001, ..ok.clone() },
    ] {
        assert!(matches!(att::save_place(&t.db, &t.all, &t.clinic, &wrong, now_ms()).await, Err(StoreError::Invalid(_))), "{wrong:?}");
    }
    let other = Scope { all: false, clinics: vec!["other".into()], company_admin: false };
    assert!(att::save_place(&t.db, &other, &t.clinic, &ok, now_ms()).await.is_err());
    assert_eq!(att::place(&t.db, &t.clinic).await.unwrap(), ok);
    // Off: nobody can check in.
    att::save_place(&t.db, &t.all, &t.clinic, &ClinicPlace { on: false, ..ok }, now_ms()).await.unwrap();
    assert!(att::press(&t.db, &t.user("nurse@demo").await, Press::In, &fix(0.0), now_ms()).await.is_err());
    assert!(att::save_rules(&t.db, &Rules { close_after_hours: 0, ..Rules::default() }).await.is_err());
}

#[tokio::test]
async fn a_day_in_two_parts_and_a_night() {
    let t = T::new("att-days").await;
    let (nurse, lab) = (t.user("nurse@demo").await, t.user("lab@demo").await);
    let two = t.shift(&nurse, &[("09:00", "13:00"), ("16:00", "20:00")]).await;
    for (what, at) in [(Press::In, "08:58"), (Press::Out, "13:02"), (Press::In, "16:20"), (Press::Out, "20:00")] {
        assert!(t.press(&nurse, what, at).await.ok);
    }
    let d = t.info(&nurse).await;
    assert_eq!((d.status, d.late_min, d.worked_min, d.sessions.len()), (Status::Late, 20, 464, 2));

    // "You have not checked in yet" shows from half an hour before the shift to its end, and never after a check-in.
    let due = async |who: &str, at: &str| att::mine(&t.db, who, &t.day[..7], t.at(at)).await.unwrap().due;
    t.shift(&lab, &[("09:00", "17:00")]).await;
    assert_eq!((due(&lab, "08:29").await, due(&lab, "08:31").await, due(&lab, "17:01").await), (false, true, false));
    assert!(!due(&nurse, "14:00").await, "they came this morning");

    // Late to come shows at once on the manager's list, but the day is absent only when the shift is over.
    let shop = t.user("pharmacy@demo").await;
    t.shift(&shop, &[("09:00", "17:00")]).await;
    let seen = async |at: &str| {
        let list = att::today(&t.db, &t.all, t.at(at)).await.unwrap().people;
        let day = att::day_page(&t.db, None, &shop, &t.day, t.at(at)).await.unwrap().info.status;
        (list.iter().find(|p| p.id == shop).unwrap().state, day)
    };
    assert_eq!(seen("08:50").await, ("later", Status::None));
    assert_eq!(seen("11:00").await, ("absent", Status::None));
    assert_eq!(seen("17:00").await, ("absent", Status::Absent));
    assert!(!due(&t.user("doctor@demo").await, "10:00").await, "doctors do not check in");

    // A shift changed later does not change the day; removing one that is in use is refused.
    let parts = vec![Part { start: 600, end: 1000 }];
    att::save_shift(&t.db, &ShiftInput { id: two.clone(), name: "Test".into(), parts }).await.unwrap();
    assert_eq!(t.info(&nurse).await.late_min, 20);
    assert!(matches!(att::remove_shift(&t.db, &two, now_ms()).await, Err(StoreError::Conflict(_))));

    // A night belongs to the day it began, also for someone who comes after midnight.
    t.shift(&lab, &[("20:00", "08:00")]).await;
    assert!(t.press(&lab, Press::In, "19:55").await.ok);
    assert!(t.press(&lab, Press::Out, "23:00").await.ok);
    assert!(t.press(&lab, Press::In, "+00:30").await.ok);
    assert!(t.press(&lab, Press::Out, "+08:04").await.ok);
    let d = t.info(&lab).await;
    assert_eq!((d.status, d.sessions.len(), d.worked_min), (Status::Present, 2, 185 + 454));

    // Days without a check-in: absent, but not on the weekly off nor before attendance began.
    let month = att::month(&t.db, &t.all, &t.day[..7], now_ms()).await.unwrap();
    let row = month.iter().find(|r| r.id == nurse).unwrap();
    assert_eq!((row.late_days, row.days.iter().find(|d| d.day == t.day).unwrap().status), (1, Status::Late));
    let sunday = (0..7).map(|n| add_days(&t.day, n).unwrap()).find(|d| weekday(d) == Some(7)).unwrap();
    let on = async |day: &str| att::day_page(&t.db, None, &nurse, day, now_ms()).await.unwrap().info.status;
    assert_eq!((on(&sunday).await, on(&add_days(&t.day, 1).unwrap()).await, on("2020-01-01").await), (Status::Off, Status::Absent, Status::None));
}

#[tokio::test]
async fn a_forgotten_check_out() {
    let t = T::new("att-forgot").await;
    let (nurse, desk, owner) = (t.user("nurse@demo").await, t.user("reception@demo").await, t.user("owner@demo").await);
    t.shift(&nurse, &[("09:00", "17:00")]).await;
    t.press(&nurse, Press::In, "08:56").await;
    t.press(&desk, Press::In, "09:00").await;

    // Asked once at 17:15, closed at 19:00 as 17:00; each only once however often it runs.
    assert_eq!(att::sweep(&t.db, t.at("17:14")).await.unwrap(), 0);
    assert_eq!(att::sweep(&t.db, t.at("17:16")).await.unwrap(), 1);
    assert_eq!(att::sweep(&t.db, t.at("17:20")).await.unwrap(), 0);
    assert_eq!(t.told(&nurse, "attendance.ask").await, 1);
    assert_eq!(att::sweep(&t.db, t.at("19:00")).await.unwrap(), 1);
    assert_eq!(att::sweep(&t.db, t.at("19:01")).await.unwrap(), 0);
    let d = t.info(&nurse).await;
    let s = &d.sessions[0];
    assert_eq!((d.status, s.end, s.closed_by, s.review), (Status::Review, Some(t.at("17:00")), Some(Source::System), Some(Review::Forgot)));
    assert_eq!(t.told(&nurse, "attendance.closed").await, 1);

    // No shift: closed 12 hours after check in, with no end and no hours.
    att::sweep(&t.db, t.at("21:00")).await.unwrap();
    let d = t.info(&desk).await;
    assert_eq!((d.sessions[0].closed, d.sessions[0].end, d.worked_min, d.status), (true, None, 0, Status::Review));

    // The person says when they left; the manager sees it, and it can be said again.
    let ask = async |who: &str, time: &str| att::ask_correction(&t.db, who, &s.id, time, "Late dressing", now_ms()).await;
    assert!(matches!(ask(&desk, "18:20").await, Err(StoreError::NotFound)), "someone else's day");
    ask(&nurse, "18:30").await.unwrap();
    ask(&nurse, "18:20").await.unwrap();
    assert_eq!(t.told(&owner, "attendance.request").await, 1);
    let board = att::today(&t.db, &t.all, now_ms()).await.unwrap();
    assert_eq!(board.review.len(), 2);
    let r = board.review.iter().find(|r| r.user_id == nurse).unwrap();
    assert_eq!((r.says, r.why), (Some(t.at("18:20")), Some(Review::Forgot)));

    // A clinic admin does not decide about their own time; another clinic's never sees it.
    let own = Scope { all: false, clinics: vec![t.clinic.clone()], company_admin: false };
    let other = Scope { all: false, clinics: vec!["other".into()], company_admin: false };
    let say = |left: &str, note: &str| Decision { left_at: left.into(), overtime: true, note: note.into() };
    assert!(att::decide(&t.db, &own, &nurse, &s.id, &say("18:20", "me"), now_ms()).await.is_err());
    assert!(matches!(att::decide(&t.db, &other, &owner, &s.id, &say("18:20", "x"), now_ms()).await, Err(StoreError::NotFound)));
    assert!(att::decide(&t.db, &own, &owner, &s.id, &say("18:20", " "), now_ms()).await.is_err(), "a changed time needs a note");
    att::decide(&t.db, &own, &owner, &s.id, &say("18:20", "Asked the doctor"), now_ms()).await.unwrap();
    let d = t.info(&nurse).await;
    assert_eq!((d.status, d.sessions[0].end, d.overtime_min, d.sessions[0].says), (Status::Present, Some(t.at("18:20")), 80, None));
    assert_eq!(t.count("attendance_punches WHERE source = 'system' AND kind = 'out'").await, 2, "the first record stays");
    assert!(matches!(ask(&nurse, "18:40").await, Err(StoreError::Conflict(_))), "already decided");
    assert_eq!(att::review_count(&t.db, &t.all, now_ms()).await.unwrap(), 1);

    let trail = att::day_page(&t.db, Some(&t.all), &nurse, &t.day, now_ms()).await.unwrap().trail;
    let words: Vec<&str> = trail.iter().map(|l| l.what.as_str()).collect();
    assert_eq!(words, ["Checked in", "Asked if still at work", "Checked out by the system", "Owner wrote: left at 18:20"]);
    assert_eq!(trail[0].more.as_deref(), Some("20 m from the clinic, inside. Their first time"));
}

#[tokio::test]
async fn still_working_and_a_late_real_check_out() {
    let t = T::new("att-stay").await;
    let (nurse, lab) = (t.user("nurse@demo").await, t.user("lab@demo").await);
    t.shift(&nurse, &[("09:00", "17:00")]).await;
    t.press(&nurse, Press::In, "09:00").await;
    assert!(att::press(&t.db, &nurse, Press::Stay, &fix(0.0), t.at("16:00")).await.is_err(), "the shift is not over");
    assert_eq!(att::press(&t.db, &nurse, Press::Stay, &fix(500.0), t.at("17:15")).await.unwrap().why, Some("outside"));
    t.press(&nurse, Press::Stay, "17:15").await;
    assert!(att::press(&t.db, &nurse, Press::Stay, &fix(0.0), t.at("17:16")).await.is_err(), "once is enough until 19:00");
    assert_eq!(att::sweep(&t.db, t.at("19:10")).await.unwrap(), 0);
    assert_eq!(att::sweep(&t.db, t.at("19:15")).await.unwrap(), 1, "asked again");
    let mine = att::mine(&t.db, &nurse, &t.day[..7], t.at("19:20")).await.unwrap().open.unwrap();
    assert_eq!((mine.ended, mine.close_at), (true, t.at("21:00")));
    t.press(&nurse, Press::Out, "20:00").await;
    let d = t.info(&nurse).await;
    assert_eq!((d.status, d.overtime_min, d.sessions[0].review), (Status::Review, 0, Some(Review::Overtime)));
    // The same time needs no note, though it was pressed at some second within the minute.
    att::decide(&t.db, &t.all, "boss", &d.sessions[0].id, &Decision { left_at: "20:00".into(), overtime: true, note: String::new() }, now_ms()).await.unwrap();
    let d = t.info(&nurse).await;
    assert_eq!((d.status, d.overtime_min), (Status::Present, 180));

    // A clinic PC was offline: the system closed the day, then the real check-out arrives. The real one counts.
    t.shift(&lab, &[("09:00", "17:00")]).await;
    t.press(&lab, Press::In, "09:00").await;
    att::sweep(&t.db, t.at("19:00")).await.unwrap();
    let q = t.db.sql(
        "INSERT INTO attendance_punches (id, user_id, clinic_id, day, kind, at, made_at, source, pairs_with, overtime_min, version, updated_at, updated_by_device) \
         SELECT 'real', user_id, clinic_id, day, 'out', ?, ?, 'phone', id, 0, 1, 1, 'pc' FROM attendance_punches WHERE user_id = ? AND kind = 'in'",
    );
    sqlx::query(&q).bind(t.at("16:40")).bind(t.at("16:40")).bind(&lab).execute(t.db.pool()).await.unwrap();
    let d = t.info(&lab).await;
    assert_eq!((d.status, d.sessions[0].end, d.sessions[0].closed_by), (Status::Present, Some(t.at("16:40")), Some(Source::Phone)));
}

#[tokio::test]
async fn what_a_manager_writes() {
    let t = T::new("att-manager").await;
    let (nurse, owner) = (t.user("nurse@demo").await, t.user("owner@demo").await);
    let add = |day: &str, came: &str, left: &str, note: &str| AddTime {
        user_id: nurse.clone(),
        day: day.into(),
        came: came.into(),
        left: left.into(),
        note: note.into(),
    };
    let day = t.day.clone();
    for wrong in [add(&day, "09:00", "", "x"), add(&day, "09:00", "17:00", ""), add(&day, "9", "17:00", "x"), add("2020-01-01", "09:00", "17:00", "x")] {
        assert!(att::add_time(&t.db, &t.all, &owner, &wrong, now_ms()).await.is_err(), "{wrong:?}");
    }
    att::add_time(&t.db, &t.all, &owner, &add(&day, "09:00", "13:00", "Phone was dead"), now_ms()).await.unwrap();
    assert!(matches!(att::add_time(&t.db, &t.all, &owner, &add(&day, "12:00", "14:00", "x"), now_ms()).await, Err(StoreError::Conflict(_))), "overlaps");
    att::add_time(&t.db, &t.all, &owner, &add(&day, "14:00", "17:00", "Same"), now_ms()).await.unwrap();
    assert_eq!(t.info(&nurse).await.worked_min, 420);

    // Check out now, with a reason; once.
    let lab = t.user("lab@demo").await;
    t.press(&lab, Press::In, "09:00").await;
    let id = t.info(&lab).await.sessions[0].id.clone();
    assert!(att::check_out_now(&t.db, &t.all, &owner, &id, " ", t.at("11:00")).await.is_err());
    att::check_out_now(&t.db, &t.all, &owner, &id, "Went home sick", t.at("11:00")).await.unwrap();
    assert!(matches!(att::check_out_now(&t.db, &t.all, &owner, &id, "again", t.at("11:01")).await, Err(StoreError::Conflict(_))));
    let d = t.info(&lab).await;
    assert_eq!((d.worked_min, d.sessions[0].closed_by), (120, Some(Source::Manager)));

    // Two taps at the same moment make one check-in.
    let scan = t.user("scan@demo").await;
    let f = fix(0.0);
    let (a, b) = tokio::join!(att::press(&t.db, &scan, Press::In, &f, t.at("09:00")), att::press(&t.db, &scan, Press::In, &f, t.at("09:00")));
    assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
    assert_eq!(t.info(&scan).await.sessions.len(), 1);
}

#[tokio::test]
async fn with_a_pin_at_the_desk() {
    let t = T::new("att-screen").await;
    let owner = t.user("owner@demo").await;
    let seats = admin::usage(&t.db).await.unwrap().staff;
    let input = |role: &str, on: bool| StaffInput {
        name: "Leela".into(),
        email: if on { "leela@demo".into() } else { String::new() },
        password: None,
        roles: vec![Grant { role: role.into(), clinic_id: Some(t.clinic.clone()) }],
        never_signs_in: !on,
        ..StaffInput::default()
    };
    // Someone who never signs in: no email, no seat of the plan, never an admin.
    assert!(admin::save_staff(&t.db, &t.all, &owner, None, &input("clinic_admin", false)).await.is_err());
    let leela = admin::save_staff(&t.db, &t.all, &owner, None, &input("support_staff", false)).await.unwrap();
    admin::save_staff(&t.db, &t.all, &owner, None, &StaffInput { name: "Mini".into(), ..input("support_staff", false) }).await.unwrap();
    assert_eq!((leela.email.as_str(), leela.can_sign_in), ("", false));
    assert_eq!(admin::usage(&t.db).await.unwrap().staff, seats);
    assert!(admin::reset_password(&t.db, &t.all, &leela.id, "longenough1").await.is_err());

    // On the screen only with a PIN, at their own clinic.
    assert!(att::at_screen(&t.db, &t.clinic).await.unwrap().is_empty());
    let press = async |pin: &str, what: Press, at: i64| att::press_at_screen(&t.db, &t.clinic, &leela.id, pin, what, at).await;
    assert!(matches!(press("1111", Press::In, t.at("09:00")).await, Err(StoreError::NotFound)), "no PIN yet");
    let pin = att::set_pin(&t.db, &t.all, &leela.id, true).await.unwrap().unwrap();
    assert!(pin.len() == 4 && pin.chars().all(|c| c.is_ascii_digit()));
    assert_eq!(t.count(&format!("change_log WHERE data LIKE '%{pin}%' AND table_name = 'staff_pins'")).await, 0);
    let list = att::at_screen(&t.db, &t.clinic).await.unwrap();
    assert_eq!(list.iter().map(|p| (p.name.as_str(), p.role, p.since)).collect::<Vec<_>>(), [("Leela", "Support staff", None)]);
    assert!(att::press_at_screen(&t.db, "elsewhere", &leela.id, &pin, Press::In, t.at("09:00")).await.is_err());

    // In and out; twice is refused.
    assert!(matches!(press(&pin, Press::Out, t.at("08:59")).await, Err(StoreError::Conflict(_))));
    press(&pin, Press::In, t.at("09:00")).await.unwrap();
    assert!(matches!(press(&pin, Press::In, t.at("09:01")).await, Err(StoreError::Conflict(_))));
    assert_eq!(att::at_screen(&t.db, &t.clinic).await.unwrap()[0].since, Some(t.at("09:00")));
    press(&pin, Press::Out, t.at("13:00")).await.unwrap();
    let page = att::day_page(&t.db, Some(&t.all), &leela.id, &t.day, now_ms()).await.unwrap();
    assert_eq!((page.info.sessions.len(), page.info.sessions[0].end), (1, Some(t.at("13:00"))));
    assert_eq!(page.trail[0].what, "Checked in at the attendance screen");

    // Five wrong PINs: the right one has to wait too, and works after.
    let wrong = if pin == "9876" { "9875" } else { "9876" };
    for _ in 0..4 {
        assert!(matches!(press(wrong, Press::In, t.at("16:00")).await, Err(StoreError::Invalid(_))));
    }
    press(&pin, Press::In, t.at("16:01")).await.unwrap();
    for _ in 0..5 {
        assert!(matches!(press(wrong, Press::Out, t.at("17:00")).await, Err(StoreError::Invalid(_))));
    }
    assert!(matches!(press(&pin, Press::Out, t.at("17:05")).await, Err(StoreError::Conflict(_))));
    press(&pin, Press::Out, t.at("17:11")).await.unwrap();

    // A new PIN ends the old one; without one they are off the screen.
    let new = att::set_pin(&t.db, &t.all, &leela.id, true).await.unwrap().unwrap();
    if new != pin {
        assert!(press(&pin, Press::In, t.at("18:00")).await.is_err());
    }
    att::set_pin(&t.db, &t.all, &leela.id, false).await.unwrap();
    assert!(att::at_screen(&t.db, &t.clinic).await.unwrap().is_empty());
    let other = Scope { all: false, clinics: vec!["elsewhere".into()], company_admin: false };
    assert!(att::set_pin(&t.db, &other, &leela.id, true).await.is_err(), "not their manager");

    // Later they sign in after all: an email and a first password; turned off again, they are out at once.
    let on = StaffInput { password: Some("first-pass-1".into()), ..input("support_staff", true) };
    assert!(admin::save_staff(&t.db, &t.all, &owner, Some(&leela.id), &input("support_staff", true)).await.is_err(), "no password");
    admin::save_staff(&t.db, &t.all, &owner, Some(&leela.id), &on).await.unwrap();
    let (token, _) = auth::login(&t.db, "leela@demo", "first-pass-1", "d").await.unwrap();
    assert_eq!(admin::usage(&t.db).await.unwrap().staff, seats + 1);
    let off = admin::save_staff(&t.db, &t.all, &owner, Some(&leela.id), &input("support_staff", false)).await.unwrap();
    assert_eq!((off.email.as_str(), off.can_sign_in), ("leela@demo", false));
    assert!(auth::user_by_token(&t.db, &token).await.is_err() && auth::login(&t.db, "leela@demo", "first-pass-1", "d").await.is_err());
    assert!(admin::save_staff(&t.db, &t.all, &owner, Some(&owner), &input("receptionist", false)).await.is_err(), "never oneself");
}
