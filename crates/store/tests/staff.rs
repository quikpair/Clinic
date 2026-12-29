//! Leave, holidays, the roster, the staff record and salary (doc 13). The month is the one before this, so it is over.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::attendance::{HOUR, MINUTE, Part, Status};
use clinicflow_domain::booking::{add_days, minutes, weekday};
use clinicflow_domain::payroll::{Extra, Pay, Per};
use clinicflow_store::repo::admin::Scope;
use clinicflow_store::repo::attendance::{self as att, AddTime, ClinicPlace, ShiftInput, StaffShiftInput};
use clinicflow_store::repo::leave::{self, HolidayIn, LeaveIn, TypeIn};
use clinicflow_store::repo::payroll::{self, AdvanceIn, Bank, DocumentIn, ProfileIn};
use clinicflow_store::repo::{accounts, demo};
use clinicflow_store::seal::Sealer;
use clinicflow_store::{Db, StoreError, day_ms, now_ms, today};

struct T {
    db: Db,
    dir: std::path::PathBuf,
    clinic: String,
    all: Scope,
    month: String,
    /// Its days that are not Sundays.
    work: Vec<String>,
    all_days: Vec<String>,
    shift: String,
    boss: String,
    nurse: String,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn is_conflict<X: std::fmt::Debug>(r: Result<X, StoreError>) -> String {
    match r {
        Err(StoreError::Conflict(m)) => m,
        x => panic!("expected a conflict, got {x:?}"),
    }
}

fn is_invalid<X: std::fmt::Debug>(r: Result<X, StoreError>) -> String {
    match r {
        Err(StoreError::Invalid(m)) => m,
        x => panic!("expected it to be refused, got {x:?}"),
    }
}

impl T {
    async fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("cf-{name}-{}", clinicflow_domain::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::connect(&clinicflow_store::testing::database_url(&dir, "t").await.unwrap(), "test").await.unwrap();
        db.migrate_tenant().await.unwrap();
        demo::seed(&db).await.unwrap();
        let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY id LIMIT 1").fetch_one(db.pool()).await.unwrap();
        let first = format!("{}-01", &today()[..7]);
        let month = add_days(&first, -1).unwrap()[..7].to_owned();
        let all_days: Vec<String> = (0..31).filter_map(|n| add_days(&format!("{month}-01"), n)).filter(|d| d.starts_with(&month)).collect();
        let work = all_days.iter().filter(|d| weekday(d) != Some(7)).cloned().collect();
        let long_ago = day_ms(&all_days[0]) - 40 * 24 * HOUR;
        let all = Scope { all: true, clinics: vec![], company_admin: true };
        let place = ClinicPlace { on: true, lat: Some(11.2588), lng: Some(75.7804), radius_m: 100 };
        att::save_place(&db, &all, &clinic, &place, long_ago).await.unwrap();
        let shift = ShiftInput { id: String::new(), name: "Day".into(), parts: vec![Part { start: minutes("09:00"), end: minutes("17:00") }] };
        let shift = att::save_shift(&db, &shift).await.unwrap();
        let id = async |email: &str| -> String {
            sqlx::query_scalar(&db.sql("SELECT id FROM users WHERE email = ?")).bind(email).fetch_one(db.pool()).await.unwrap()
        };
        let (boss, nurse) = (id("owner@demo").await, id("nurse@demo").await);
        let s = StaffShiftInput { shift_id: Some(shift.clone()), off_days: "7".into(), checks_in: true };
        att::set_staff_shift(&db, &all, &nurse, &s, long_ago).await.unwrap();
        T { db, dir, clinic, all, month, work, all_days, shift, boss, nurse }
    }
    async fn status(&self, day: &str) -> Status {
        self.info(day).await.status
    }
    async fn info(&self, day: &str) -> att::DayInfo {
        att::day_page(&self.db, None, &self.nurse, day, now_ms()).await.unwrap().info
    }
    /// As if entered on the last day of the month, when all of it is still near enough.
    fn then(&self) -> i64 {
        day_ms(self.all_days.last().unwrap()) + 23 * HOUR
    }
    async fn worked(&self, days: &[String], came: &str, left: &str) {
        for day in days {
            let t = AddTime { user_id: self.nurse.clone(), day: day.clone(), came: came.into(), left: left.into(), note: "No phone".into() };
            att::add_time(&self.db, &self.all, &self.boss, &t, self.then()).await.unwrap();
        }
    }
    fn leave(&self, kind: &str, from: &str, to: &str) -> LeaveIn {
        LeaveIn { type_id: kind.into(), from_day: from.into(), to_day: to.into(), half: false, reason: "Family".into() }
    }
    async fn ask(&self, l: &LeaveIn) -> Result<String, StoreError> {
        leave::ask(&self.db, &self.nurse, l, self.then()).await
    }
    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {sql}")).fetch_one(self.db.pool()).await.unwrap()
    }
    async fn bank_balance(&self) -> i64 {
        accounts::balances(&self.db).await.unwrap().iter().find(|a| a.account.id == "bank").unwrap().balance
    }
}

#[tokio::test]
async fn leave_and_holidays() {
    let t = T::new("leave").await;
    let (a, b) = (t.work[2].clone(), t.work[3].clone());
    assert_eq!(t.status(&a).await, Status::Absent);

    let id = t.ask(&t.leave("casual", &a, &b)).await.unwrap();
    assert_eq!(t.status(&a).await, Status::Absent, "asking changes nothing yet");
    is_conflict(t.ask(&t.leave("sick", &b, &b)).await);
    assert_eq!(leave::board(&t.db, &t.all, t.then()).await.unwrap().open.len(), 1);
    is_invalid(leave::decide(&t.db, &t.all, &t.boss, &id, false, "", now_ms()).await);

    // Nobody but a company admin approves their own.
    let own = Scope { all: true, clinics: vec![], company_admin: false };
    is_invalid(leave::decide(&t.db, &own, &t.nurse, &id, true, "", now_ms()).await);
    leave::decide(&t.db, &t.all, &t.boss, &id, true, "", now_ms()).await.unwrap();
    is_conflict(leave::decide(&t.db, &t.all, &t.boss, &id, true, "", now_ms()).await);
    let info = t.info(&a).await;
    assert_eq!((info.status, info.note.as_deref(), info.leave_halves, info.unpaid_halves), (Status::Leave, Some("Casual leave"), 2, 0));

    // Twelve days a year; a Sunday inside costs nothing.
    let days = leave::balances(&t.db, &t.nurse, &a[..4]).await.unwrap();
    let left = |v: &[leave::Balance], k: &str| v.iter().find(|b| b.kind.id == k).unwrap().left.clone();
    assert_eq!((left(&days, "casual"), left(&days, "unpaid")), (Some("10".into()), None));
    let sunday = t.all_days.iter().find(|d| weekday(d) == Some(7)).unwrap();
    is_invalid(t.ask(&t.leave("casual", sunday, sunday)).await);
    let far = add_days(&t.all_days[0], 40).unwrap();
    let long = add_days(&far, 20).unwrap();
    assert!(is_invalid(t.ask(&t.leave("casual", &far, &long)).await).contains("days are left"));

    // Half a day: worked in full still counts as half worked and half leave.
    let half = LeaveIn { half: true, ..t.leave("unpaid", &t.work[4], "") };
    let hid = t.ask(&half).await.unwrap();
    leave::decide(&t.db, &t.all, &t.boss, &hid, true, "", now_ms()).await.unwrap();
    assert_eq!(t.info(&t.work[4]).await.unpaid_halves, 2, "half leave without pay, and absent the other half");
    t.worked(&t.work[4..5], "13:00", "17:00").await;
    let info = t.info(&t.work[4]).await;
    assert_eq!((info.worked_halves, info.leave_halves, info.unpaid_halves, info.late_min), (1, 0, 1, 0));

    // A holiday; put on the roster that day, they are expected.
    let h = HolidayIn { clinic_id: String::new(), day: t.work[5].clone(), name: "Onam".into() };
    let hol = leave::add_holiday(&t.db, &t.all, &h).await.unwrap();
    is_conflict(leave::add_holiday(&t.db, &t.all, &h).await);
    let info = t.info(&t.work[5]).await;
    assert_eq!((info.status, info.note.as_deref(), info.unpaid_halves), (Status::Holiday, Some("Onam"), 0));
    leave::set_day(&t.db, &t.all, &t.nurse, &t.work[5], &t.shift, t.then()).await.unwrap();
    assert_eq!(t.status(&t.work[5]).await, Status::Absent);
    leave::set_day(&t.db, &t.all, &t.nurse, &t.work[5], "usual", t.then()).await.unwrap();
    assert_eq!(t.status(&t.work[5]).await, Status::Holiday);
    leave::remove_holiday(&t.db, &t.all, &hol, now_ms()).await.unwrap();
    assert_eq!(t.status(&t.work[5]).await, Status::Absent);

    // Taken back by the manager: the day is what it was.
    leave::cancel(&t.db, Some(&t.all), &t.boss, &id, now_ms()).await.unwrap();
    assert_eq!(t.status(&a).await, Status::Absent);
    assert_eq!(left(&leave::balances(&t.db, &t.nurse, &a[..4]).await.unwrap(), "casual"), Some("12".into()));

    // The clinic's own kind of leave, and a usual one changed.
    let mut tx = t.db.begin().await.unwrap();
    is_invalid(leave::save_type(&mut tx, &TypeIn { name: "Sick leave".into(), is_active: true, ..Default::default() }).await);
    leave::save_type(&mut tx, &TypeIn { name: "Maternity leave".into(), days_a_year: 182, is_paid: true, is_active: true, ..Default::default() })
        .await
        .unwrap();
    leave::save_type(&mut tx, &TypeIn { id: "sick".into(), name: "Sick leave".into(), days_a_year: 8, is_paid: true, is_active: true }).await.unwrap();
    let kinds = leave::types(&mut tx).await.unwrap();
    assert_eq!((kinds.len(), kinds[1].days_a_year), (5, 8));
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_doctors_leave_stops_booking() {
    let t = T::new("doctorleave").await;
    let (doctor, user): (String, String) =
        sqlx::query_as("SELECT id, user_id FROM practitioners WHERE user_id IS NOT NULL AND deleted_at IS NULL LIMIT 1").fetch_one(t.db.pool()).await.unwrap();
    let day = add_days(&today(), 9).unwrap();
    let id = leave::ask(&t.db, &user, &t.leave("casual", &day, ""), now_ms()).await.unwrap();
    leave::decide(&t.db, &t.all, &t.boss, &id, true, "", now_ms()).await.unwrap();
    let off = format!("schedule_exceptions WHERE practitioner_id = '{doctor}' AND starts_at = '{day}T00:00' AND deleted_at IS NULL");
    assert_eq!(t.count(&off).await, 1);
    // It has not begun, so the doctor can take it back, and booking opens again.
    leave::cancel(&t.db, None, &user, &id, now_ms()).await.unwrap();
    assert_eq!(t.count(&off).await, 0);
}

#[tokio::test]
async fn the_roster() {
    let t = T::new("roster").await;
    let monday = (0..7).map(|n| add_days(&today(), 7 + n).unwrap()).find(|d| weekday(d) == Some(1)).unwrap();
    let night = ShiftInput { id: String::new(), name: "Night".into(), parts: vec![Part { start: minutes("20:00"), end: minutes("08:00") }] };
    let night = att::save_shift(&t.db, &night).await.unwrap();
    let day = |n: i64| add_days(&monday, n).unwrap();
    let set = async |d: &str, what: &str| leave::set_day(&t.db, &t.all, &t.nurse, d, what, now_ms()).await;
    set(&day(0), &night).await.unwrap();
    set(&day(1), "off").await.unwrap();
    set(&day(6), &t.shift).await.unwrap();
    is_invalid(set(&day(2), "nothing").await);

    let row = async |from: String| {
        let r = att::roster(&t.db, &t.all, &from, now_ms()).await.unwrap();
        r.people.into_iter().find(|p| p.id == t.nurse).unwrap().cells
    };
    let c = row(monday.clone()).await;
    assert_eq!((c[0].shift.as_str(), c[0].own, c[1].off, c[2].shift.as_str(), c[2].own), ("Night", true, true, "Day", false));
    assert_eq!((c[6].shift.as_str(), c[6].off), ("Day", false), "works on the weekly off");

    // A shift on the roster cannot go; next week gets the same.
    is_conflict(att::remove_shift(&t.db, &night, now_ms()).await);
    assert_eq!(leave::copy_week(&t.db, &t.all, &day(7), now_ms()).await.unwrap(), 3);
    let c = row(day(7)).await;
    assert_eq!((c[0].shift.as_str(), c[1].off, c[2].own), ("Night", true, false));
    // Back to the usual week and on again: one row for the day throughout.
    set(&day(0), "usual").await.unwrap();
    assert_eq!(row(monday.clone()).await[0].shift, "Day");
    set(&day(0), &night).await.unwrap();
    assert_eq!(row(monday.clone()).await[0].shift, "Night");
    let mine = att::mine(&t.db, &t.nurse, &today()[..7], now_ms()).await.unwrap();
    assert_eq!(mine.week.len(), 7);
}

#[tokio::test]
async fn a_months_salary() {
    let t = T::new("salary").await;
    let n = t.work.len();
    let start = t.bank_balance().await;
    let pay = Pay {
        per: Per::Month,
        amount: 3_000_000,
        overtime_hour: 10_000,
        allowances: vec![Extra { name: "Travel".into(), amount: 100_000 }],
        deductions: vec![Extra { name: "PF".into(), amount: 180_000 }],
    };
    payroll::set_pay(&t.db, &t.nurse, &t.month, &pay, &t.boss).await.unwrap();
    is_invalid(payroll::set_pay(&t.db, &t.nurse, "soon", &pay, &t.boss).await);

    // One day absent, one on leave without pay, one on casual leave, the rest worked.
    t.worked(&t.work[3..], "09:00", "17:00").await;
    for (i, kind) in [(1, "unpaid"), (2, "casual")] {
        leave::give(&t.db, &t.all, &t.boss, &t.nurse, &t.leave(kind, &t.work[i], ""), t.then()).await.unwrap();
    }

    let advance = AdvanceIn { amount: 500_000, monthly: 200_000, day: t.work[0].clone(), account: "bank".into(), note: None };
    is_invalid(payroll::give_advance(&t.db, &t.nurse, &AdvanceIn { monthly: 600_000, ..advance.clone() }, &t.boss, now_ms()).await);
    payroll::give_advance(&t.db, &t.nurse, &advance, &t.boss, now_ms()).await.unwrap();
    assert_eq!(t.bank_balance().await, start - 500_000);

    is_invalid(payroll::begin(&t.db, &today()[..7], &t.boss, day_ms(&format!("{}-02", &today()[..7]))).await);
    let run = payroll::begin(&t.db, &t.month, &t.boss, now_ms()).await.unwrap();
    is_conflict(payroll::begin(&t.db, &t.month, &t.boss, now_ms()).await);

    let days = t.all_days.len() as i64;
    let base = (3_000_000 * (2 * days - 4) + days) / (2 * days);
    let see = async || payroll::page(&t.db, &run, now_ms()).await.unwrap();
    let p = see().await;
    assert_eq!(p.problems, Vec::<String>::new());
    assert_eq!((p.lines.len(), p.lines[0].time.unpaid_halves, p.lines[0].time.worked_halves), (1, 4, 2 * (n as i64 - 3)));
    let net = base + 100_000 - 180_000 - 200_000;
    assert_eq!((p.lines[0].sum.base, p.lines[0].sum.advance, p.run.total), (base, 200_000, net));

    // A change needs a reason, and is in the total.
    is_invalid(payroll::adjust(&t.db, &run, &t.nurse, 50_000, " ", now_ms()).await);
    payroll::adjust(&t.db, &run, &t.nurse, 50_000, "Festival bonus", now_ms()).await.unwrap();
    let net = net + 50_000;
    assert_eq!(see().await.run.total, net);

    // An unanswered request, old figures, and one's own salary stop it.
    let asked = t.ask(&t.leave("sick", &t.work[0], "")).await.unwrap();
    assert!(is_conflict(payroll::approve(&t.db, &run, &t.boss, true, net, now_ms()).await).contains("leave request"));
    leave::cancel(&t.db, None, &t.nurse, &asked, now_ms()).await.unwrap();
    is_conflict(payroll::approve(&t.db, &run, &t.boss, true, net - 1, now_ms()).await);
    is_conflict(payroll::approve(&t.db, &run, &t.nurse, false, net, now_ms()).await);
    is_conflict(payroll::pay(&t.db, &run, "bank", &today(), &t.boss, now_ms()).await);
    payroll::approve(&t.db, &run, &t.boss, true, net, now_ms()).await.unwrap();

    // The month is closed.
    let late = AddTime { user_id: t.nurse.clone(), day: t.work[0].clone(), came: "09:00".into(), left: "17:00".into(), note: "Late".into() };
    is_conflict(att::add_time(&t.db, &t.all, &t.boss, &late, t.then()).await);
    is_conflict(leave::set_day(&t.db, &t.all, &t.nurse, &t.work[0], "off", t.then()).await);
    is_conflict(t.ask(&t.leave("sick", &t.work[0], "")).await);
    is_conflict(leave::add_holiday(&t.db, &t.all, &HolidayIn { day: t.work[0].clone(), name: "Late".into(), ..Default::default() }).await);
    is_conflict(payroll::set_pay(&t.db, &t.nurse, &t.month, &pay, &t.boss).await);

    // Paid: one expense, without the name. The person sees the slip only now.
    assert!(payroll::slip(&t.db, &run, &t.nurse, true).await.is_err());
    payroll::pay(&t.db, &run, "bank", &today(), &t.boss, now_ms()).await.unwrap();
    is_conflict(payroll::pay(&t.db, &run, "bank", &today(), &t.boss, now_ms()).await);
    assert_eq!(t.bank_balance().await, start - 500_000 - net);
    let note: String = sqlx::query_scalar("SELECT note FROM expenses WHERE source = 'payroll'").fetch_one(t.db.pool()).await.unwrap();
    assert!(note.starts_with("Salaries, ") && note.ends_with("1 person"), "{note}");
    assert_eq!(payroll::my_slips(&t.db, &t.nurse).await.unwrap()[0].net, net);
    let (name, pdf) = payroll::slip(&t.db, &run, &t.nurse, true).await.unwrap();
    assert!(name.starts_with("Salary slip, ") && pdf.starts_with(b"%PDF"));
    let words = String::from_utf8_lossy(&pdf);
    assert!(words.contains("Perinthalmanna") && !words.contains("city"), "the address as words");
    let me = async || payroll::people(&t.db).await.unwrap().into_iter().find(|p| p.id == t.nurse).unwrap();
    assert_eq!(me().await.owes, 300_000);
    is_conflict(payroll::cancel_advance(&t.db, &me().await.advances[0].id).await);

    // Cancelled after it was paid: the bank does not change, the money is an advance, and the month is open.
    is_invalid(payroll::cancel(&t.db, &run, "", &t.boss).await);
    payroll::cancel(&t.db, &run, "Wrong days", &t.boss).await.unwrap();
    assert_eq!(t.bank_balance().await, start - 500_000 - net);
    assert_eq!(me().await.owes, 500_000 + net);
    att::add_time(&t.db, &t.all, &t.boss, &late, t.then()).await.unwrap();
    let again = payroll::begin(&t.db, &t.month, &t.boss, now_ms()).await.unwrap();
    let p = payroll::page(&t.db, &again, now_ms()).await.unwrap();
    assert_eq!((p.lines[0].time.unpaid_halves, p.lines[0].sum.adjust), (2, 0));

    // Amounts are never in the change log, which every clinic PC gets.
    for word in [net.to_string(), "3000000".into(), "Festival".into()] {
        assert_eq!(t.count(&format!("change_log WHERE table_name LIKE 'payroll%' AND data LIKE '%{word}%'")).await, 0, "{word}");
        assert_eq!(t.count(&format!("change_log WHERE table_name LIKE 'staff_%' AND data LIKE '%{word}%'")).await, 0, "{word}");
    }
}

#[tokio::test]
async fn joined_and_left() {
    let t = T::new("joined").await;
    let pay = Pay { amount: 3_000_000, ..Pay::default() };
    payroll::set_pay(&t.db, &t.nurse, &t.month, &pay, &t.boss).await.unwrap();
    t.worked(&t.work, "09:00", "17:00").await;
    let sealer = Sealer::from_base64(&Sealer::generate_base64()).unwrap();
    let from = &t.all_days[9];
    let p = ProfileIn { joined_on: Some(from.clone()), ..Default::default() };
    payroll::save_record(&t.db, &sealer, &t.all, &t.nurse, &p).await.unwrap();
    let run = payroll::begin(&t.db, &t.month, &t.boss, now_ms()).await.unwrap();
    let page = payroll::page(&t.db, &run, now_ms()).await.unwrap();
    assert_eq!(page.lines[0].time.employed_days, t.all_days.len() as i64 - 9);

    // Deactivated without a leaving date: asked for, not paid for ever.
    sqlx::query(&t.db.sql("UPDATE users SET status = 'inactive' WHERE id = ?")).bind(&t.nurse).execute(t.db.pool()).await.unwrap();
    let page = payroll::page(&t.db, &run, now_ms()).await.unwrap();
    assert!(page.lines.is_empty() && page.problems[0].contains("leaving date"), "{:?}", page.problems);
}

#[tokio::test]
async fn the_staff_record() {
    let t = T::new("record").await;
    let sealer = Sealer::from_base64(&Sealer::generate_base64()).unwrap();
    let bank = Bank { holder: "Nisha".into(), bank: "HDFC Bank".into(), account: "5010 0123 4321".into(), ifsc: "hdfc0001234".into() };
    let p = ProfileIn { designation: Some("Staff nurse".into()), bank: Some(bank.clone()), ..Default::default() };
    is_invalid(payroll::save_record(&t.db, &sealer, &t.all, &t.nurse, &ProfileIn { bank: Some(Bank { ifsc: "HDFC".into(), ..bank }), ..p.clone() }).await);
    payroll::save_record(&t.db, &sealer, &t.all, &t.nurse, &p).await.unwrap();
    // Saving the rest later leaves the account as it is.
    payroll::save_record(&t.db, &sealer, &t.all, &t.nurse, &ProfileIn { bank: None, ..p }).await.unwrap();
    let r = payroll::record(&t.db, &t.all, &t.nurse).await.unwrap();
    assert_eq!(r.profile.bank_hint.as_deref(), Some("HDFC Bank, ending 4321"));
    let kept: String = sqlx::query_scalar("SELECT bank_sealed FROM staff_profiles").fetch_one(t.db.pool()).await.unwrap();
    assert!(!kept.contains("4321"));
    assert_eq!(payroll::bank(&t.db, &sealer, &t.all, &t.nurse).await.unwrap().account, "501001234321");
    let elsewhere = Scope { all: false, clinics: vec!["elsewhere".into()], company_admin: false };
    assert!(matches!(payroll::record(&t.db, &elsewhere, &t.nurse).await, Err(StoreError::NotFound)));

    // Told once for each date it runs out.
    let doc = |d: i64| DocumentIn { name: "Nursing council".into(), expires_on: add_days(&today(), d), ..Default::default() };
    payroll::save_document(&t.db, &t.all, &t.nurse, &doc(20)).await.unwrap();
    payroll::save_document(&t.db, &t.all, &t.nurse, &doc(60)).await.unwrap();
    assert_eq!(payroll::sweep(&t.db, now_ms()).await.unwrap(), 1);
    assert_eq!(payroll::sweep(&t.db, now_ms()).await.unwrap(), 0);
    let id = payroll::record(&t.db, &t.all, &t.nurse).await.unwrap().documents[0].id.clone();
    payroll::save_document(&t.db, &t.all, &t.nurse, &DocumentIn { id: id.clone(), ..doc(25) }).await.unwrap();
    assert_eq!(payroll::sweep(&t.db, now_ms()).await.unwrap(), 1);
    payroll::remove_document(&t.db, &t.all, &t.nurse, &id).await.unwrap();
    assert_eq!(payroll::record(&t.db, &t.all, &t.nurse).await.unwrap().documents.len(), 1);
    let _ = (MINUTE, &t.clinic);
}
