//! Leave, holidays and the roster (doc 13 §1.5 and §2). What they make of a day is worked out in [`super::attendance`].

use super::admin::Scope;
use super::attendance::{self as att, halves_text, may_decide, note_of, short_day};
use super::doctors::{self, TimeOffInput};
use super::lab::{V, insert, update};
use super::notifications::notify_clinic;
use crate::{Db, Result, StoreError, Tx, day_ms, day_of};
use clinicflow_domain::booking::add_days;
use clinicflow_domain::new_id;
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Longer than maternity leave.
const LONGEST_DAYS: i64 = 200;
const LOOK_BACK_DAYS: i64 = 62;
const DAY: i64 = 86_400_000;

fn bad<T>(msg: impl Into<String>) -> Result<T> {
    Err(StoreError::Invalid(msg.into()))
}

fn conflict<T>(msg: impl Into<String>) -> Result<T> {
    Err(StoreError::Conflict(msg.into()))
}

// ---------------------------------------------------------------- the kinds of leave

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Type {
    pub id: String,
    pub name: String,
    /// 0: as many as needed.
    pub days_a_year: i64,
    pub is_paid: i64,
    pub is_active: i64,
}

/// The kinds every clinic starts with; a change to one is kept as a row with the same id.
const USUAL: [(&str, &str, i64, i64); 4] =
    [("casual", "Casual leave", 12, 1), ("sick", "Sick leave", 12, 1), ("earned", "Earned leave", 15, 1), ("unpaid", "Leave without pay", 0, 0)];

pub(super) fn usual_name(id: &str) -> Option<&'static str> {
    USUAL.iter().find(|u| u.0 == id).map(|u| u.1)
}

pub async fn types(tx: &mut Tx) -> Result<Vec<Type>> {
    let q = tx.sql("SELECT id, name, days_a_year, is_paid, is_active FROM leave_types WHERE deleted_at IS NULL ORDER BY name, id");
    let mut rows: Vec<Type> = sqlx::query_as(&q).fetch_all(&mut *tx.tx).await?;
    let mut out = vec![];
    for (id, name, days_a_year, is_paid) in USUAL {
        let at = rows.iter().position(|r| r.id == id);
        out.push(at.map(|i| rows.remove(i)).unwrap_or(Type { id: id.into(), name: name.into(), days_a_year, is_paid, is_active: 1 }));
    }
    out.extend(rows);
    Ok(out)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TypeIn {
    pub id: String,
    pub name: String,
    pub days_a_year: i64,
    pub is_paid: bool,
    pub is_active: bool,
}

pub async fn save_type(tx: &mut Tx, t: &TypeIn) -> Result<String> {
    let name = t.name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return bad("Give the leave a name (up to 40 letters)");
    }
    if !(0..=366).contains(&t.days_a_year) {
        return bad("Days a year: 0 (as many as needed) to 366");
    }
    let known = types(tx).await?;
    if known.iter().any(|k| k.id != t.id && k.name.eq_ignore_ascii_case(name)) {
        return bad("Another kind of leave has this name");
    }
    if !t.id.is_empty() && !known.iter().any(|k| k.id == t.id) {
        return Err(StoreError::NotFound);
    }
    let cols = [
        ("name", V::T(Some(name))),
        ("days_a_year", V::N(Some(t.days_a_year))),
        ("is_paid", V::N(Some(t.is_paid.into()))),
        ("is_active", V::N(Some(t.is_active.into()))),
    ];
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM leave_types WHERE id = ?");
    let stored: i64 = sqlx::query_scalar(&q).bind(&t.id).fetch_one(&mut *tx.tx).await?;
    let id = if t.id.is_empty() { new_id() } else { t.id.clone() };
    if stored > 0 {
        update(tx, "leave_types", &id, &cols).await?
    } else {
        insert(tx, "leave_types", &id, &cols).await?
    }
    Ok(id)
}

// ---------------------------------------------------------------- asking and answering

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Request {
    pub id: String,
    pub user_id: String,
    pub user_name: Option<String>,
    pub clinic_id: String,
    pub type_id: String,
    /// As it is called now.
    #[sqlx(default)]
    pub type_name: Option<String>,
    pub from_day: String,
    pub to_day: String,
    pub is_half: i64,
    pub is_paid: i64,
    pub reason: Option<String>,
    /// open | approved | rejected | cancelled
    pub status: String,
    pub created_at: i64,
    pub decided_name: Option<String>,
    pub decision_note: Option<String>,
    pub schedule_exception_id: Option<String>,
}

const REQUEST: &str = "SELECT l.id, l.user_id, u.name AS user_name, l.clinic_id, l.type_id, t.name AS type_name, l.from_day, l.to_day, l.is_half, l.is_paid, l.reason, l.status, \
     l.created_at, d.name AS decided_name, l.decision_note, l.schedule_exception_id FROM leave_requests l LEFT JOIN users u ON u.id = l.user_id \
     LEFT JOIN users d ON d.id = l.decided_by LEFT JOIN leave_types t ON t.id = l.type_id WHERE l.deleted_at IS NULL";

impl Request {
    fn named(mut self) -> Request {
        self.type_name = self.type_name.or_else(|| usual_name(&self.type_id).map(Into::into));
        self
    }
    /// "24 Dec to 26 Dec", "24 Dec, half a day".
    fn when(&self) -> String {
        when(&self.from_day, &self.to_day, self.is_half == 1)
    }
}

fn when(from: &str, to: &str, half: bool) -> String {
    match (from == to, half) {
        (_, true) => format!("{}, half a day", short_day(from)),
        (true, _) => short_day(from),
        _ => format!("{} to {}", short_day(from), short_day(to)),
    }
}

async fn request(tx: &mut Tx, id: &str) -> Result<Request> {
    let q = tx.sql(&format!("{REQUEST} AND l.id = ?"));
    let r: Option<Request> = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
    r.map(Request::named).ok_or(StoreError::NotFound)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LeaveIn {
    pub type_id: String,
    pub from_day: String,
    /// Empty: the same day.
    pub to_day: String,
    pub half: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Balance {
    #[serde(flatten)]
    pub kind: Type,
    /// Half days taken or asked for this year.
    pub used_halves: i64,
    /// None: no limit.
    pub left: Option<String>,
}

/// Half days of each kind a person has taken or asked for, in a year.
async fn used(db: &Db, user_id: &str, year: &str) -> Result<BTreeMap<String, i64>> {
    let q = db.sql("SELECT type_id, from_day, to_day, is_half FROM leave_requests WHERE user_id = ? AND status IN ('open', 'approved') AND from_day <= ? AND to_day >= ? AND deleted_at IS NULL");
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as(&q).bind(user_id).bind(format!("{year}-12-31")).bind(format!("{year}-01-01")).fetch_all(db.pool()).await?;
    let mut out = BTreeMap::new();
    for (kind, from, to, half) in rows {
        let cost = att::leave_cost(db, user_id, &from, &to, half == 1).await?;
        *out.entry(kind).or_default() += cost.get(year).copied().unwrap_or(0);
    }
    Ok(out)
}

pub async fn balances(db: &Db, user_id: &str, year: &str) -> Result<Vec<Balance>> {
    let used = used(db, user_id, year).await?;
    let mut tx = db.begin().await?;
    let kinds = types(&mut tx).await?;
    tx.rollback().await?;
    Ok(kinds
        .into_iter()
        .map(|kind| {
            let used_halves = used.get(&kind.id).copied().unwrap_or(0);
            let left = (kind.days_a_year > 0).then(|| halves_text((kind.days_a_year * 2 - used_halves).max(0)));
            Balance { kind, used_halves, left }
        })
        .filter(|b| b.kind.is_active == 1 || b.used_halves > 0)
        .collect())
}

async fn months_open(tx: &mut Tx, from: &str, to: &str) -> Result<()> {
    let mut day = from.to_owned();
    loop {
        att::check_open(tx, &day).await?;
        if day.as_str() >= to {
            return Ok(());
        }
        let next = day_of(day_ms(&format!("{}-28", &day[..7])) + 7 * DAY);
        day = if next.as_str() > to { to.to_owned() } else { next };
    }
}

/// Checked and written down; returns its id. `by_manager`: written for the person.
async fn write(db: &Db, clinic: &str, user_id: &str, l: &LeaveIn, by_manager: bool, now: i64) -> Result<String> {
    let from = l.from_day.trim();
    let to = Some(l.to_day.trim()).filter(|t| !t.is_empty()).unwrap_or(from);
    if day_ms(from) == 0 || day_ms(to) == 0 {
        return bad("Choose the days");
    }
    let days = (day_ms(to) - day_ms(from)) / DAY;
    if days < 0 {
        return bad("The last day is on or after the first");
    }
    if days > LONGEST_DAYS {
        return bad(format!("Leave is at most {LONGEST_DAYS} days at a time"));
    }
    if l.half && days > 0 {
        return bad("Half a day is for one day");
    }
    let today = day_of(now);
    if from < add_days(&today, -LOOK_BACK_DAYS).unwrap_or_default().as_str() {
        return bad("That is more than two months ago");
    }
    let reason = note_of(&l.reason)?;
    if reason.is_none() && !by_manager {
        return bad("Say why, in a few words");
    }
    let cost = att::leave_cost(db, user_id, from, to, l.half).await?;
    if cost.values().sum::<i64>() == 0 {
        return bad("Those are days off already");
    }
    let mut tx = db.begin().await?;
    // One at a time for one person, so two requests cannot both take the last day.
    tx.next_number("attendance.hold", user_id, "").await?;
    let kind = types(&mut tx).await?.into_iter().find(|t| t.id == l.type_id && t.is_active == 1);
    let Some(kind) = kind else { return bad("Choose the kind of leave") };
    months_open(&mut tx, from, to).await?;
    let q = tx.sql("SELECT from_day, to_day, is_half FROM leave_requests WHERE user_id = ? AND status IN ('open', 'approved') AND from_day <= ? AND to_day >= ? AND deleted_at IS NULL LIMIT 1");
    let same: Option<(String, String, i64)> = sqlx::query_as(&q).bind(user_id).bind(to).bind(from).fetch_optional(&mut *tx.tx).await?;
    if let Some((a, b, half)) = same {
        return conflict(format!("There is leave already for {}", when(&a, &b, half == 1)));
    }
    if kind.days_a_year > 0 {
        for (year, halves) in &cost {
            let left = kind.days_a_year * 2 - used(db, user_id, year).await?.get(&kind.id).copied().unwrap_or(0);
            if *halves > left {
                return bad(format!("{}: {} days are left in {year}, and this needs {}", kind.name, halves_text(left.max(0)), halves_text(*halves)));
            }
        }
    }
    let id = new_id();
    let cols = [
        ("user_id", V::T(Some(user_id))),
        ("clinic_id", V::T(Some(clinic))),
        ("type_id", V::T(Some(&kind.id))),
        ("from_day", V::T(Some(from))),
        ("to_day", V::T(Some(to))),
        ("is_half", V::N(Some(l.half.into()))),
        ("is_paid", V::N(Some(kind.is_paid))),
        ("reason", V::T(reason)),
        ("status", V::T(Some("open"))),
        ("created_at", V::N(Some(now))),
    ];
    insert(&mut tx, "leave_requests", &id, &cols).await?;
    if !by_manager {
        let name: String = sqlx::query_scalar(&tx.sql("SELECT name FROM users WHERE id = ?")).bind(user_id).fetch_one(&mut *tx.tx).await?;
        let body = format!("{name}, {}: {}", kind.name, when(from, to, l.half));
        let bosses = [Role::CompanyAdmin, Role::ClinicAdmin];
        notify_clinic(&mut tx, &bosses, clinic, Some(user_id), "leave.request", "Leave to approve", &body, "/staff").await?;
    }
    tx.commit().await?;
    Ok(id)
}

pub async fn ask(db: &Db, user_id: &str, l: &LeaveIn, now: i64) -> Result<String> {
    let q = db.sql("SELECT clinic_id FROM user_clinics WHERE user_id = ? AND deleted_at IS NULL ORDER BY is_default DESC, clinic_id LIMIT 1");
    let clinic: Option<String> = sqlx::query_scalar(&q).bind(user_id).fetch_optional(db.pool()).await?;
    let Some(clinic) = clinic else { return bad("You are not in a clinic yet. Ask your administrator.") };
    write(db, &clinic, user_id, l, false, now).await
}

/// A manager writes someone's leave: approved at once.
pub async fn give(db: &Db, scope: &Scope, by: &str, user_id: &str, l: &LeaveIn, now: i64) -> Result<Decided> {
    let clinic = att::check_person(db, scope, user_id).await?;
    may_decide(scope, by, user_id, &clinic)?;
    let id = write(db, &clinic, user_id, l, true, now).await?;
    decide(db, scope, by, &id, true, "", now).await
}

/// What a manager should do next.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Decided {
    /// Bookings this doctor has on those days.
    pub bookings: i64,
}

pub async fn decide(db: &Db, scope: &Scope, by: &str, id: &str, yes: bool, note: &str, now: i64) -> Result<Decided> {
    let note = note_of(note)?;
    let mut tx = db.begin().await?;
    let r = request(&mut tx, id).await?;
    may_decide(scope, by, &r.user_id, &r.clinic_id)?;
    tx.next_number("attendance.hold", &r.user_id, "").await?;
    if request(&mut tx, id).await?.status != "open" {
        return conflict("This was already answered");
    }
    if !yes && note.is_none() {
        return bad("Say why not");
    }
    let mut out = Decided::default();
    let mut exception = None;
    if yes {
        months_open(&mut tx, &r.from_day, &r.to_day).await?;
        let q = tx.sql("SELECT id FROM practitioners WHERE user_id = ? AND deleted_at IS NULL LIMIT 1");
        let doctor: Option<String> = sqlx::query_scalar(&q).bind(&r.user_id).fetch_optional(&mut *tx.tx).await?;
        if let Some(d) = doctor {
            let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM appointments WHERE practitioner_id = ? AND starts_at >= ? AND starts_at <= ? AND status IN ('booked', 'confirmed') AND deleted_at IS NULL");
            out.bookings =
                sqlx::query_scalar(&q).bind(&d).bind(format!("{}T00:00", r.from_day)).bind(format!("{}T23:59", r.to_day)).fetch_one(&mut *tx.tx).await?;
            // Half a day: nobody said which half, so booking goes on and the desk is told.
            if r.is_half == 0 {
                let t = TimeOffInput {
                    kind: "leave".into(),
                    clinic_id: None,
                    from_date: r.from_day.clone(),
                    to_date: Some(r.to_day.clone()),
                    from_time: None,
                    to_time: None,
                    reason: r.type_name.clone(),
                    slot_minutes: None,
                };
                exception = Some(doctors::insert_exception(&mut tx, &d, &t, Some(by)).await?);
            }
        }
    }
    let cols = [
        ("status", V::T(Some(if yes { "approved" } else { "rejected" }))),
        ("decided_by", V::T(Some(by))),
        ("decided_at", V::N(Some(now))),
        ("decision_note", V::T(note)),
        ("schedule_exception_id", V::T(exception.as_deref())),
    ];
    update(&mut tx, "leave_requests", id, &cols).await?;
    if by != r.user_id {
        let words = format!("{}, {}{}", r.type_name.clone().unwrap_or_default(), r.when(), note.map(|n| format!(": {n}")).unwrap_or_default());
        let title = if yes { "Your leave is approved" } else { "Your leave is not approved" };
        att::tell(&mut tx, &r.user_id, &r.clinic_id, "leave.decided", title, words).await?;
    }
    tx.commit().await?;
    Ok(out)
}

/// Taken back: by the person while it waits or has not begun, by a manager as long as the salary is open.
pub async fn cancel(db: &Db, scope: Option<&Scope>, by: &str, id: &str, now: i64) -> Result<()> {
    let mut tx = db.begin().await?;
    let r = request(&mut tx, id).await?;
    match scope {
        Some(s) => may_decide(s, by, &r.user_id, &r.clinic_id)?,
        None if r.user_id != by => return Err(StoreError::NotFound),
        None if r.status == "approved" && r.from_day <= day_of(now) => return conflict("It has begun. Ask your manager to change it."),
        None => {}
    }
    if !["open", "approved"].contains(&r.status.as_str()) {
        return conflict("This was already answered");
    }
    if r.status == "approved" {
        months_open(&mut tx, &r.from_day, &r.to_day).await?;
    }
    if let Some(e) = &r.schedule_exception_id {
        doctors::drop_exception(&mut tx, e).await?;
    }
    update(&mut tx, "leave_requests", id, &[("status", V::T(Some("cancelled"))), ("decided_by", V::T(Some(by))), ("decided_at", V::N(Some(now)))]).await?;
    if scope.is_some() && by != r.user_id {
        let words = format!("{}, {}", r.type_name.clone().unwrap_or_default(), r.when());
        att::tell(&mut tx, &r.user_id, &r.clinic_id, "leave.decided", "Your leave was taken back", words).await?;
    }
    tx.commit().await
}

#[derive(Debug, Clone, Serialize)]
pub struct MyLeave {
    pub balances: Vec<Balance>,
    pub requests: Vec<Request>,
}

pub async fn mine(db: &Db, user_id: &str, now: i64) -> Result<MyLeave> {
    let q = db.sql(&format!("{REQUEST} AND l.user_id = ? ORDER BY l.from_day DESC, l.created_at DESC LIMIT 50"));
    let rows: Vec<Request> = sqlx::query_as(&q).bind(user_id).fetch_all(db.pool()).await?;
    Ok(MyLeave { balances: balances(db, user_id, &day_of(now)[..4]).await?, requests: rows.into_iter().map(Request::named).collect() })
}

#[derive(Debug, Clone, Serialize)]
pub struct Waiting {
    #[serde(flatten)]
    pub request: Request,
    /// Days left of this kind, with this request taken off.
    pub left: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Board {
    pub open: Vec<Waiting>,
    /// Answered, from two months back on.
    pub rest: Vec<Request>,
}

/// Staff › Leave.
pub async fn board(db: &Db, scope: &Scope, now: i64) -> Result<Board> {
    let since = add_days(&day_of(now), -LOOK_BACK_DAYS).unwrap_or_default();
    let q = db.sql(&format!("{REQUEST} AND (l.status = 'open' OR l.to_day >= ?) ORDER BY l.from_day, l.created_at"));
    let rows: Vec<Request> = sqlx::query_as(&q).bind(since).fetch_all(db.pool()).await?;
    let (mut open, mut rest) = (vec![], vec![]);
    for r in rows.into_iter().map(Request::named).filter(|r| scope.clinic(&r.clinic_id)) {
        if r.status == "open" {
            let left = balances(db, &r.user_id, &r.from_day[..4]).await?.into_iter().find(|b| b.kind.id == r.type_id).and_then(|b| b.left);
            open.push(Waiting { request: r, left });
        } else {
            rest.push(r);
        }
    }
    rest.reverse();
    Ok(Board { open, rest })
}

pub async fn open_count(db: &Db, scope: &Scope) -> Result<i64> {
    let clinics: Vec<String> =
        sqlx::query_scalar("SELECT clinic_id FROM leave_requests WHERE status = 'open' AND deleted_at IS NULL").fetch_all(db.pool()).await?;
    Ok(clinics.iter().filter(|c| scope.clinic(c)).count() as i64)
}

// ---------------------------------------------------------------- holidays

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Holiday {
    pub id: String,
    pub clinic_id: Option<String>,
    pub clinic_name: Option<String>,
    pub day: String,
    pub name: String,
}

pub async fn holidays(db: &Db, scope: &Scope, year: &str) -> Result<Vec<Holiday>> {
    let q = db.sql("SELECT h.id, h.clinic_id, c.name AS clinic_name, h.day, h.name FROM holidays h LEFT JOIN clinics c ON c.id = h.clinic_id WHERE h.deleted_at IS NULL AND h.day >= ? AND h.day <= ? ORDER BY h.day, h.name");
    let all: Vec<Holiday> = sqlx::query_as(&q).bind(format!("{year}-01-01")).bind(format!("{year}-12-31")).fetch_all(db.pool()).await?;
    Ok(all.into_iter().filter(|h| h.clinic_id.as_ref().is_none_or(|c| scope.clinic(c))).collect())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HolidayIn {
    /// Empty: every clinic.
    pub clinic_id: String,
    pub day: String,
    pub name: String,
}

pub async fn add_holiday(db: &Db, scope: &Scope, h: &HolidayIn) -> Result<String> {
    let name = h.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return bad("Give the holiday a name");
    }
    if day_ms(&h.day) == 0 {
        return bad("Pick the day");
    }
    let clinic = Some(h.clinic_id.as_str()).filter(|c| !c.is_empty());
    match clinic {
        Some(c) if !scope.clinic(c) => return Err(StoreError::NotFound),
        None => att::check_whole_company(db, scope).await?,
        _ => {}
    }
    let mut tx = db.begin().await?;
    att::check_open(&mut tx, &h.day).await?;
    let q = tx.sql("SELECT name FROM holidays WHERE day = ? AND (clinic_id IS NULL OR clinic_id = ?) AND deleted_at IS NULL LIMIT 1");
    let there: Option<String> = sqlx::query_scalar(&q).bind(&h.day).bind(clinic).fetch_optional(&mut *tx.tx).await?;
    if let Some(n) = there {
        return conflict(format!("{} is already a holiday: {n}", short_day(&h.day)));
    }
    let id = new_id();
    insert(&mut tx, "holidays", &id, &[("clinic_id", V::T(clinic)), ("day", V::T(Some(&h.day))), ("name", V::T(Some(name)))]).await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn remove_holiday(db: &Db, scope: &Scope, id: &str, now: i64) -> Result<()> {
    let mut tx = db.begin().await?;
    let q = tx.sql("SELECT clinic_id, day FROM holidays WHERE id = ? AND deleted_at IS NULL");
    let (clinic, day): (Option<String>, String) = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    match &clinic {
        Some(c) if !scope.clinic(c) => return Err(StoreError::NotFound),
        None => att::check_whole_company(db, scope).await?,
        _ => {}
    }
    att::check_open(&mut tx, &day).await?;
    update(&mut tx, "holidays", id, &[("deleted_at", V::N(Some(now)))]).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- the roster

/// `None`: as in the usual week.
async fn write_entry(tx: &mut Tx, user_id: &str, day: &str, what: Option<Option<&str>>, now: i64) -> Result<()> {
    let id = format!("{user_id}:{day}");
    let q = tx.sql("SELECT CAST(CASE WHEN deleted_at IS NULL THEN 1 ELSE 0 END AS BIGINT), shift_id FROM roster_entries WHERE id = ?");
    let there: Option<(i64, Option<String>)> = sqlx::query_as(&q).bind(&id).fetch_optional(&mut *tx.tx).await?;
    match (what, there) {
        (None, Some((1, _))) => update(tx, "roster_entries", &id, &[("deleted_at", V::N(Some(now)))]).await,
        (None, _) => Ok(()),
        (Some(s), Some((1, had))) if had.as_deref() == s => Ok(()),
        (Some(s), Some(_)) => update(tx, "roster_entries", &id, &[("shift_id", V::T(s)), ("deleted_at", V::N(None))]).await,
        (Some(s), None) => insert(tx, "roster_entries", &id, &[("user_id", V::T(Some(user_id))), ("day", V::T(Some(day))), ("shift_id", V::T(s))]).await,
    }
}

fn check_day(day: &str, now: i64) -> Result<()> {
    let today = day_of(now);
    let (first, last) = (add_days(&today, -LOOK_BACK_DAYS).unwrap_or_default(), add_days(&today, 366).unwrap_or_default());
    if day_ms(day) == 0 || day < first.as_str() || day > last.as_str() { bad("Pick a day from two months back to a year ahead") } else { Ok(()) }
}

/// `what`: usual | off | a shift's id.
pub async fn set_day(db: &Db, scope: &Scope, user_id: &str, day: &str, what: &str, now: i64) -> Result<()> {
    check_day(day, now)?;
    att::check_person(db, scope, user_id).await?;
    let mut tx = db.begin().await?;
    att::check_open(&mut tx, day).await?;
    let what = match what {
        "usual" => None,
        "off" => Some(None),
        s => {
            let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM shifts WHERE id = ? AND deleted_at IS NULL");
            let n: i64 = sqlx::query_scalar(&q).bind(s).fetch_one(&mut *tx.tx).await?;
            if n == 0 {
                return bad("Choose a shift");
            }
            Some(Some(s))
        }
    };
    write_entry(&mut tx, user_id, day, what, now).await?;
    tx.commit().await
}

/// The week that begins on `from` gets what the week before has, for this manager's people. Days that are over stay.
pub async fn copy_week(db: &Db, scope: &Scope, from: &str, now: i64) -> Result<usize> {
    check_day(from, now)?;
    let today = day_of(now);
    let mine = att::roster(db, scope, from, now).await?;
    let mut tx = db.begin().await?;
    let mut n = 0;
    for day in mine.days.iter().filter(|d| **d >= today) {
        att::check_open(&mut tx, day).await?;
        let before = add_days(day, -7).unwrap_or_default();
        for p in &mine.people {
            let q = tx.sql("SELECT r.shift_id FROM roster_entries r LEFT JOIN shifts s ON s.id = r.shift_id WHERE r.id = ? AND r.deleted_at IS NULL AND s.deleted_at IS NULL");
            let had: Option<Option<String>> = sqlx::query_scalar(&q).bind(format!("{}:{before}", p.id)).fetch_optional(&mut *tx.tx).await?;
            write_entry(&mut tx, &p.id, day, had.as_ref().map(|s| s.as_deref()), now).await?;
            n += usize::from(had.is_some());
        }
    }
    tx.commit().await?;
    Ok(n)
}
