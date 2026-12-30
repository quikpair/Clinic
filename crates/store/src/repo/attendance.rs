//! Attendance (doc 13, mock-up docs/mockups/attendance.html): the clinic's place, shifts, Check in and Check out, what a
//! manager corrects, and closing a forgotten check-out. The rules are in `clinicflow_domain::attendance`; the time and
//! the distance are always worked out here, never taken from the app.

use super::admin::{self, Scope};
use super::auth::{hash_password, verify_password};
use super::lab::{V, insert};
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, day_ms, day_of};
use clinicflow_domain::attendance::{
    self as rules, HOUR, KEEP_POINTS_DAYS, Kind, MINUTE, OLDEST_FIX_S, Part, Place, Point, Punch, RADIUS_M, Review, Rules, Session, Shift, Source, Status,
    Where,
};
use clinicflow_domain::booking::{add_days, hhmm, minutes, weekday};
use clinicflow_domain::new_id;
use clinicflow_domain::report::{Kind as Show, Table};
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

/// "Still working" moves the limit on by this.
const STAY_MS: i64 = 2 * HOUR;
/// How far back a day can wait for review, and be corrected.
const LOOK_BACK_DAYS: i64 = 62;
const RULES_KEY: &str = "attendance.rules";

fn bad<T>(msg: impl Into<String>) -> Result<T> {
    Err(StoreError::Invalid(msg.into()))
}

fn shift_day(day: &str, n: i64) -> String {
    add_days(day, n).unwrap_or_else(|| day.to_owned())
}

/// "17:05", in clinic time.
pub fn clock(ms: i64) -> String {
    hhmm((ms - day_ms(&day_of(ms))) / MINUTE)
}

/// A time typed for a day, "18:20"; one before `after` is meant for the next morning.
fn time_on(day: &str, t: &str, after: Option<i64>) -> Result<i64> {
    let good =
        t.split_once(':').is_some_and(|(h, m)| h.len() == 2 && m.len() == 2 && h.parse::<u8>().is_ok_and(|h| h < 24) && m.parse::<u8>().is_ok_and(|m| m < 60));
    if !good || day_ms(day) == 0 {
        return bad("Give the time, like 18:20");
    }
    let at = day_ms(day) + minutes(t) * MINUTE;
    Ok(if after.is_some_and(|a| at <= a) { at + 24 * HOUR } else { at })
}

// ---------------------------------------------------------------- the company's rules, places and shifts

pub async fn rules(db: &Db) -> Result<Rules> {
    let v: Option<String> = sqlx::query_scalar(&db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
        .bind(RULES_KEY)
        .fetch_optional(db.pool())
        .await?;
    let text = v.and_then(|v| serde_json::from_str::<String>(&v).ok()).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

pub async fn save_rules(db: &Db, r: &Rules) -> Result<()> {
    if let Some(p) = r.problem() {
        return bad(p);
    }
    let mut tx = db.begin().await?;
    tx.set_setting(RULES_KEY, &json!(r).to_string()).await?;
    tx.commit().await
}

/// Settings › Clinics › Attendance place.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClinicPlace {
    pub on: bool,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub radius_m: i64,
}

type PlaceRow = (String, String, Option<i64>, Option<i64>, Option<i64>, i64, Option<String>);
const PLACE_COLS: &str = "id, name, geo_lat_e7, geo_lng_e7, geo_radius_m, attendance_on, attendance_since";

pub async fn place(db: &Db, clinic_id: &str) -> Result<ClinicPlace> {
    let r: PlaceRow = sqlx::query_as(&db.sql(&format!("SELECT {PLACE_COLS} FROM clinics WHERE id = ? AND deleted_at IS NULL")))
        .bind(clinic_id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    let at = r.2.zip(r.3).map(|(lat_e7, lng_e7)| Point { lat_e7, lng_e7 }.degrees());
    Ok(ClinicPlace { on: r.5 == 1, lat: at.map(|a| a.0), lng: at.map(|a| a.1), radius_m: r.4.unwrap_or(100) })
}

pub async fn save_place(db: &Db, scope: &Scope, clinic_id: &str, p: &ClinicPlace, now: i64) -> Result<ClinicPlace> {
    if !scope.clinic(clinic_id) {
        return bad("You can only change your own clinics");
    }
    place(db, clinic_id).await?;
    let at = match (p.lat, p.lng) {
        (None, None) => None,
        (Some(a), Some(b)) => {
            Some(Point::from_degrees(a, b).ok_or_else(|| StoreError::Invalid("That is not a place: latitude and longitude, like 11.2588 and 75.7804".into()))?)
        }
        _ => return bad("Fill in both latitude and longitude"),
    };
    if p.on && at.is_none() {
        return bad("Set the clinic's place first, then turn attendance on");
    }
    if !(RADIUS_M.0..=RADIUS_M.1).contains(&p.radius_m) {
        return bad(format!("Radius: {} to {} metres", RADIUS_M.0, RADIUS_M.1));
    }
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql(
        "UPDATE clinics SET geo_lat_e7 = ?, geo_lng_e7 = ?, geo_radius_m = ?, attendance_on = ?, attendance_since = COALESCE(attendance_since, ?), \
         version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    );
    sqlx::query(&q)
        .bind(at.map(|a| a.lat_e7))
        .bind(at.map(|a| a.lng_e7))
        .bind(p.radius_m)
        .bind(p.on as i64)
        .bind(p.on.then(|| day_of(now)))
        .bind(hlc)
        .bind(dev)
        .bind(clinic_id)
        .execute(&mut *tx.tx)
        .await?;
    let point = at.map(|a| a.degrees()).map(|(a, b)| format!("{a:.6}, {b:.6}")).unwrap_or_else(|| "none".into());
    tx.log("clinics", clinic_id, "update", &json!({"attendance": if p.on { "on" } else { "off" }, "place": point, "radius_m": p.radius_m})).await?;
    tx.commit().await?;
    place(db, clinic_id).await
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftInfo {
    pub id: String,
    pub name: String,
    pub parts: Vec<Part>,
    pub people: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ShiftInput {
    /// Empty: a new one.
    pub id: String,
    pub name: String,
    pub parts: Vec<Part>,
}

pub async fn save_shift(db: &Db, s: &ShiftInput) -> Result<String> {
    let mut parts = s.parts.clone();
    parts.sort_by_key(|p| p.start);
    let name = s.name.trim();
    if let Some(p) = (Shift { name: name.into(), parts: parts.clone(), ..Shift::default() }).problem() {
        return bad(p);
    }
    let text = json!(parts).to_string();
    let mut tx = db.begin().await?;
    let id = if s.id.is_empty() {
        let id = new_id();
        insert(&mut tx, "shifts", &id, &[("name", V::T(Some(name))), ("parts", V::T(Some(&text)))]).await?;
        id
    } else {
        let (hlc, dev) = (tx.hlc(), tx.device());
        let q =
            tx.sql("UPDATE shifts SET name = ?, parts = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND deleted_at IS NULL");
        let n = sqlx::query(&q).bind(name).bind(&text).bind(hlc).bind(dev).bind(&s.id).execute(&mut *tx.tx).await?.rows_affected();
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        tx.log("shifts", &s.id, "update", &json!({"times": times(&parts)})).await?;
        s.id.clone()
    };
    tx.commit().await?;
    Ok(id)
}

/// A shift nobody has any more.
pub async fn remove_shift(db: &Db, id: &str, now: i64) -> Result<()> {
    let office = Office::load(db, None).await?;
    let today = day_of(now);
    let has = |p: &&Person| p.assigned(&today).is_some_and(|a| a.shift_id.as_deref() == Some(id));
    let to_come = |p: &&Person| p.roster.iter().any(|(d, s)| *d >= today && s.as_deref() == Some(id));
    let on_it = office.people.iter().filter(|p| p.active).filter(|p| has(p) || to_come(p)).count();
    if on_it > 0 {
        return Err(StoreError::Conflict(format!("{on_it} {} this shift. Give them another first.", if on_it == 1 { "person has" } else { "people have" })));
    }
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql("UPDATE shifts SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND deleted_at IS NULL");
    if sqlx::query(&q).bind(now).bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await?.rows_affected() == 0 {
        return Err(StoreError::NotFound);
    }
    tx.log("shifts", id, "update", &json!({"deleted_at": now})).await?;
    tx.commit().await
}

/// "09:00 to 13:00, 16:00 to 20:00".
pub fn times(parts: &[Part]) -> String {
    parts.iter().map(|p| format!("{} to {}", hhmm(p.start), hhmm(p.end))).collect::<Vec<_>>().join(", ")
}

// ---------------------------------------------------------------- the people

#[derive(Debug, Clone, sqlx::FromRow)]
struct Assigned {
    id: String,
    user_id: String,
    from_day: String,
    shift_id: Option<String>,
    off_days: String,
    checks_in: Option<i64>,
}

#[derive(Debug, Clone)]
struct Person {
    id: String,
    name: String,
    active: bool,
    roles: Vec<Role>,
    /// Theirs first.
    clinics: Vec<String>,
    /// Oldest first.
    shifts: Vec<Assigned>,
    /// Days that differ from the usual week: the shift, or none for a day off.
    roster: HashMap<String, Option<String>>,
    /// Approved only.
    leave: Vec<Away>,
}

/// Approved leave.
#[derive(Debug, Clone, sqlx::FromRow)]
pub(super) struct Away {
    pub user_id: String,
    pub from_day: String,
    pub to_day: String,
    pub is_half: i64,
    pub is_paid: i64,
    pub name: Option<String>,
    pub type_id: String,
}

impl Person {
    fn away(&self, day: &str) -> Option<&Away> {
        self.leave.iter().find(|l| l.from_day.as_str() <= day && l.to_day.as_str() >= day)
    }
    fn assigned(&self, day: &str) -> Option<&Assigned> {
        self.shifts.iter().rev().find(|a| a.from_day.as_str() <= day)
    }
    /// Does this person check in at all? Doctors only when the company or their own setting says so.
    fn applies(&self, r: &Rules) -> bool {
        let own = self.shifts.last().and_then(|a| a.checks_in);
        own.map(|c| c == 1).unwrap_or(r.doctors || !self.roles.contains(&Role::Doctor))
    }
    fn role(&self) -> &'static str {
        self.roles.first().map(|r| r.label()).unwrap_or("Staff")
    }
    fn off(&self, day: &str) -> bool {
        if let Some(r) = self.roster.get(day) {
            return r.is_none();
        }
        let w = weekday(day).unwrap_or(0).to_string();
        self.assigned(day).is_some_and(|a| a.off_days.split(',').any(|d| d == w))
    }
}

struct ClinicInfo {
    name: String,
    on: bool,
    place: Option<Place>,
    since: Option<String>,
}

/// All that is needed to say what a day is, apart from the record itself.
struct Office {
    rules: Rules,
    /// Removed ones too: old days still name them. (name, parts, removed)
    shifts: HashMap<String, (String, Vec<Part>, bool)>,
    clinics: BTreeMap<String, ClinicInfo>,
    /// clinic, from, to (`YYYY-MM-DDTHH:MM`), why
    closed: Vec<(String, String, String, String)>,
    /// clinic (none: all), day, name
    holidays: Vec<(Option<String>, String, String)>,
    people: Vec<Person>,
}

impl Office {
    async fn load(db: &Db, only: Option<&str>) -> Result<Office> {
        let rules = rules(db).await?;
        let rows: Vec<(String, String, String, Option<i64>)> = sqlx::query_as("SELECT id, name, parts, deleted_at FROM shifts").fetch_all(db.pool()).await?;
        let shifts = rows.into_iter().map(|(id, name, parts, gone)| (id, (name, serde_json::from_str(&parts).unwrap_or_default(), gone.is_some()))).collect();
        let rows: Vec<PlaceRow> = sqlx::query_as(&format!("SELECT {PLACE_COLS} FROM clinics WHERE deleted_at IS NULL")).fetch_all(db.pool()).await?;
        let clinics = rows
            .into_iter()
            .map(|(id, name, lat, lng, radius, on, since)| {
                let place = lat.zip(lng).map(|(lat_e7, lng_e7)| Place { clinic_id: id.clone(), at: Point { lat_e7, lng_e7 }, radius_m: radius.unwrap_or(100) });
                (id, ClinicInfo { name, on: on == 1, place, since })
            })
            .collect();
        let holidays = sqlx::query_as("SELECT clinic_id, day, name FROM holidays WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
        let closed = sqlx::query_as("SELECT clinic_id, starts_at, ends_at, reason FROM clinic_closures WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;

        // One person, or everyone: the same three questions.
        let of = |col: &str| only.map(|_| format!(" AND {col} = ?")).unwrap_or_default();
        let q = db.sql(&format!("SELECT u.id, u.name, u.status, u.deleted_at FROM users u WHERE 1 = 1{} ORDER BY u.name, u.id", of("u.id")));
        let mut q = sqlx::query_as::<_, (String, String, String, Option<i64>)>(&q);
        let qc = db.sql(&format!("SELECT user_id, clinic_id FROM user_clinics WHERE deleted_at IS NULL{} ORDER BY is_default DESC, clinic_id", of("user_id")));
        let mut qc = sqlx::query_as::<_, (String, String)>(&qc);
        let qr =
            db.sql(&format!("SELECT ur.user_id, r.key FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.deleted_at IS NULL{}", of("ur.user_id")));
        let mut qr = sqlx::query_as::<_, (String, String)>(&qr);
        let qa = db.sql(&format!(
            "SELECT id, user_id, from_day, shift_id, off_days, checks_in FROM staff_shifts WHERE deleted_at IS NULL{} ORDER BY from_day, updated_at",
            of("user_id")
        ));
        let mut qa = sqlx::query_as::<_, Assigned>(&qa);
        let qo = db.sql(&format!("SELECT user_id, day, shift_id FROM roster_entries WHERE deleted_at IS NULL{}", of("user_id")));
        let mut qo = sqlx::query_as::<_, (String, String, Option<String>)>(&qo);
        let ql = db.sql(&format!(
            "SELECT l.user_id, l.from_day, l.to_day, l.is_half, l.is_paid, l.type_id, t.name FROM leave_requests l LEFT JOIN leave_types t ON t.id = l.type_id \
             WHERE l.status = 'approved' AND l.deleted_at IS NULL{} ORDER BY l.from_day",
            of("l.user_id")
        ));
        let mut ql = sqlx::query_as::<_, Away>(&ql);
        if let Some(u) = only {
            (q, qc, qr, qa, qo, ql) = (q.bind(u), qc.bind(u), qr.bind(u), qa.bind(u), qo.bind(u), ql.bind(u));
        }
        let mut people: Vec<Person> = q
            .fetch_all(db.pool())
            .await?
            .into_iter()
            .map(|(id, name, status, gone)| Person {
                id,
                name,
                active: status == "active" && gone.is_none(),
                roles: vec![],
                clinics: vec![],
                shifts: vec![],
                roster: HashMap::new(),
                leave: vec![],
            })
            .collect();
        let at: HashMap<String, usize> = people.iter().enumerate().map(|(i, p)| (p.id.clone(), i)).collect();
        for (u, c) in qc.fetch_all(db.pool()).await? {
            if let Some(i) = at.get(&u) {
                people[*i].clinics.push(c);
            }
        }
        let held = qr.fetch_all(db.pool()).await?;
        for r in Role::ALL {
            for (u, _) in held.iter().filter(|(_, k)| k == r.as_str()) {
                if let Some(p) = at.get(u).map(|i| &mut people[*i]).filter(|p| !p.roles.contains(&r)) {
                    p.roles.push(r);
                }
            }
        }
        for a in qa.fetch_all(db.pool()).await? {
            if let Some(i) = at.get(&a.user_id) {
                people[*i].shifts.push(a);
            }
        }
        for (u, day, shift) in qo.fetch_all(db.pool()).await? {
            if let Some(i) = at.get(&u) {
                people[*i].roster.insert(day, shift);
            }
        }
        for mut l in ql.fetch_all(db.pool()).await? {
            if let Some(i) = at.get(&l.user_id) {
                l.name = l.name.or_else(|| super::leave::usual_name(&l.type_id).map(Into::into));
                people[*i].leave.push(l);
            }
        }
        Ok(Office { rules, shifts, clinics, closed, holidays, people })
    }

    fn person(&self, id: &str) -> Result<&Person> {
        self.people.iter().find(|p| p.id == id).ok_or(StoreError::NotFound)
    }

    /// The shift this person has on a day, as it is kept with a check-in. None on a day off, a holiday or leave: those
    /// hours are never late.
    fn shift(&self, p: &Person, day: &str) -> Shift {
        let id = p.roster.get(day).map(|r| r.as_ref()).unwrap_or_else(|| p.assigned(day).and_then(|a| a.shift_id.as_ref()));
        let found = id.and_then(|s| self.shifts.get(s));
        let free = p.off(day) || self.holiday(p, day).is_some() || p.away(day).is_some_and(|l| l.is_half == 0);
        match found.filter(|_| !free) {
            Some((name, parts, _)) => {
                Shift { name: name.clone(), parts: parts.clone(), late_after_min: self.rules.late_after_min, half_day_min: self.rules.half_day_hours * 60 }
            }
            None => Shift::default(),
        }
    }

    /// Why nobody is expected at their clinic on this day.
    fn closed_on(&self, p: &Person, day: &str) -> Option<&str> {
        let home = p.clinics.first()?;
        let whole = |c: &&(String, String, String, String)| c.0 == *home && c.1 <= format!("{day}T00:00") && c.2 >= format!("{day}T23:59");
        self.closed.iter().find(whole).map(|c| c.3.as_str())
    }

    /// A holiday of their clinic. Someone put on the roster that day is expected all the same.
    fn holiday(&self, p: &Person, day: &str) -> Option<&str> {
        if p.roster.get(day).is_some_and(|r| r.is_some()) {
            return None;
        }
        let home = p.clinics.first()?;
        self.holidays.iter().find(|h| h.1 == day && h.0.as_ref().is_none_or(|c| c == home)).map(|h| h.2.as_str())
    }

    /// A day nobody expects them to work, whether or not they do.
    fn free(&self, p: &Person, day: &str) -> bool {
        p.off(day) || self.holiday(p, day).is_some() || self.closed_on(p, day).is_some()
    }

    /// Attendance was already on at one of their clinics.
    fn began(&self, p: &Person, day: &str) -> bool {
        p.clinics.iter().filter_map(|c| self.clinics.get(c)?.since.as_deref()).min().is_some_and(|b| day >= b)
    }

    /// Nobody has seen them yet and their shift is late to start; they may still come.
    fn not_come(&self, p: &Person, day: &str, now: i64) -> bool {
        self.began(p, day) && self.closed_on(p, day).is_none() && p.away(day).is_none() && self.shift(p, day).late_from(day_ms(day)).is_some_and(|l| now > l)
    }

    /// A day without a check-in. Absent only once the shift is over.
    fn empty_day(&self, p: &Person, day: &str, now: i64) -> Status {
        if p.off(day) {
            return Status::Off;
        }
        if self.holiday(p, day).is_some() {
            return Status::Holiday;
        }
        if self.closed_on(p, day).is_some() {
            return Status::Off;
        }
        if p.away(day).is_some_and(|l| l.is_half == 0) {
            return Status::Leave;
        }
        match self.shift(p, day).parts.last() {
            Some(last) if self.began(p, day) && now >= day_ms(day) + last.until() * MINUTE => Status::Absent,
            _ => Status::None,
        }
    }

    /// The places where this person may check in.
    fn places(&self, p: &Person) -> Vec<Place> {
        p.clinics.iter().filter_map(|c| self.clinics.get(c)).filter(|c| c.on).filter_map(|c| c.place.clone()).collect()
    }

    fn clinic_name(&self, id: &str) -> String {
        self.clinics.get(id).map(|c| c.name.clone()).unwrap_or_default()
    }
}

/// What a manager of attendance may see: an admin's clinics, or the clinics someone given the permission works in.
pub async fn scope(db: &Db, user_id: &str) -> Result<Scope> {
    let mut s = admin::scope(db, user_id).await?;
    if !s.all && s.clinics.is_empty() {
        s.clinics = sqlx::query_scalar(&db.sql("SELECT clinic_id FROM user_clinics WHERE user_id = ? AND deleted_at IS NULL"))
            .bind(user_id)
            .fetch_all(db.pool())
            .await?;
    }
    Ok(s)
}

/// Rules and shifts are the company's: only someone in charge of every clinic changes them.
pub async fn check_whole_company(db: &Db, scope: &Scope) -> Result<()> {
    let clinics: Vec<String> = sqlx::query_scalar("SELECT id FROM clinics WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
    if scope.all || clinics.iter().all(|c| scope.clinic(c)) { Ok(()) } else { bad("These are for all clinics. Ask a company admin to change them.") }
}

#[derive(Debug, Clone, Serialize)]
pub struct StaffShift {
    pub id: String,
    pub name: String,
    pub role: &'static str,
    pub shift_id: Option<String>,
    pub off_days: String,
    pub checks_in: bool,
    /// For the attendance screen.
    pub has_pin: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftBoard {
    pub shifts: Vec<ShiftInfo>,
    pub people: Vec<StaffShift>,
}

/// Staff › Shifts.
pub async fn shift_board(db: &Db, scope: &Scope, now: i64) -> Result<ShiftBoard> {
    let office = Office::load(db, None).await?;
    let pins = pins(db).await?;
    let today = day_of(now);
    let of = |p: &Person| p.assigned(&today).and_then(|a| a.shift_id.clone()).filter(|s| office.shifts.get(s).is_some_and(|s| !s.2));
    let staff = |p: &&Person| p.active && !p.clinics.is_empty();
    let mut shifts: Vec<ShiftInfo> = office
        .shifts
        .iter()
        .filter(|(_, s)| !s.2)
        .map(|(id, s)| ShiftInfo {
            id: id.clone(),
            name: s.0.clone(),
            parts: s.1.clone(),
            people: office.people.iter().filter(staff).filter(|p| of(p).as_ref() == Some(id)).count() as i64,
        })
        .collect();
    shifts.sort_by(|a, b| (a.parts.first().map(|p| p.start), &a.name, &a.id).cmp(&(b.parts.first().map(|p| p.start), &b.name, &b.id)));
    let people = office
        .people
        .iter()
        .filter(staff)
        .filter(|p| p.clinics.iter().any(|c| scope.clinic(c)))
        .map(|p| StaffShift {
            id: p.id.clone(),
            name: p.name.clone(),
            role: p.role(),
            shift_id: of(p),
            off_days: p.assigned(&today).map(|a| a.off_days.clone()).unwrap_or_default(),
            checks_in: p.applies(&office.rules),
            has_pin: pins.contains_key(&p.id),
        })
        .collect();
    Ok(ShiftBoard { shifts, people })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StaffShiftInput {
    pub shift_id: Option<String>,
    pub off_days: String,
    pub checks_in: bool,
}

/// Give a person a shift from today on.
pub async fn set_staff_shift(db: &Db, scope: &Scope, user_id: &str, s: &StaffShiftInput, now: i64) -> Result<()> {
    let office = Office::load(db, None).await?;
    let p = office.person(user_id)?;
    if !p.clinics.iter().any(|c| scope.clinic(c)) {
        return Err(StoreError::NotFound);
    }
    let shift = s.shift_id.as_deref().filter(|x| !x.is_empty());
    if shift.is_some_and(|x| office.shifts.get(x).is_none_or(|s| s.2)) {
        return bad("Choose a shift");
    }
    let mut off: Vec<i64> = s.off_days.split(',').filter(|d| !d.is_empty()).map(|d| d.parse().unwrap_or(0)).collect();
    off.sort_unstable();
    off.dedup();
    if off.iter().any(|d| !(1..=7).contains(d)) || off.len() == 7 {
        return bad("Choose the weekly off");
    }
    let off = off.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    // Only a choice that differs from the company's rule is kept, so changing the rule still reaches the others.
    let usual = office.rules.doctors || !p.roles.contains(&Role::Doctor);
    let checks_in = (s.checks_in != usual).then_some(s.checks_in as i64);
    let today = day_of(now);
    let mut tx = db.begin().await?;
    match p.shifts.last().filter(|a| a.from_day >= today) {
        Some(a) => {
            let (hlc, dev) = (tx.hlc(), tx.device());
            let q = tx.sql(
                "UPDATE staff_shifts SET shift_id = ?, off_days = ?, checks_in = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
            );
            sqlx::query(&q).bind(shift).bind(&off).bind(checks_in).bind(hlc).bind(dev).bind(&a.id).execute(&mut *tx.tx).await?;
            tx.log("staff_shifts", &a.id, "update", &json!({"shift_id": shift, "weekly_off": off})).await?;
        }
        None => {
            let cols = [
                ("user_id", V::T(Some(user_id))),
                ("from_day", V::T(Some(&today))),
                ("shift_id", V::T(shift)),
                ("off_days", V::T(Some(&off))),
                ("checks_in", V::N(checks_in)),
            ];
            insert(&mut tx, "staff_shifts", &new_id(), &cols).await?;
        }
    }
    tx.commit().await
}

// ---------------------------------------------------------------- the record

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    id: String,
    user_id: String,
    clinic_id: String,
    day: String,
    kind: String,
    at: Option<i64>,
    made_at: i64,
    source: String,
    pairs_with: Option<String>,
    shift: Option<String>,
    overtime_min: i64,
    distance_m: Option<i64>,
    device: Option<String>,
    reason: Option<String>,
    by_name: Option<String>,
}

const ROW: &str = "SELECT p.id, p.user_id, p.clinic_id, p.day, p.kind, p.at, p.made_at, p.source, p.pairs_with, p.shift, p.overtime_min, p.distance_m, p.device, \
    p.reason, u.name AS by_name FROM attendance_punches p LEFT JOIN users u ON u.id = p.by_user WHERE p.deleted_at IS NULL";

impl Row {
    fn punch(&self) -> Option<Punch> {
        let kind = match self.kind.as_str() {
            "in" => Kind::In,
            "out" => Kind::Out,
            "stay" => Kind::Stay,
            "ask" => Kind::Ask,
            _ => return None,
        };
        let source = match self.source.as_str() {
            "manager" => Source::Manager,
            "system" => Source::System,
            _ => Source::Phone,
        };
        let pairs_with = self.pairs_with.clone();
        Some(Punch { id: self.id.clone(), kind, at: self.at, made_at: self.made_at, source, pairs_with, overtime_min: self.overtime_min })
    }
    fn shift(&self) -> Shift {
        self.shift.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }
    fn shift_end(&self) -> Option<i64> {
        self.shift().end_for(day_ms(&self.day), self.at?)
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Request {
    user_id: String,
    punch_id: String,
    left_at: i64,
    reason: String,
    created_at: i64,
}

/// One person's record over some days.
#[derive(Default)]
struct Book {
    rows: Vec<Row>,
    /// Waiting for a manager.
    asked: Vec<Request>,
}

struct Stay<'a> {
    row: &'a Row,
    s: Session,
    asked: Option<&'a Request>,
}

impl Stay<'_> {
    fn waits(&self) -> bool {
        self.s.review.is_some() || self.asked.is_some()
    }
}

impl Book {
    fn stays(&self) -> Vec<Stay<'_>> {
        let punches: Vec<Punch> = self.rows.iter().filter_map(Row::punch).collect();
        rules::sessions(&punches)
            .into_iter()
            .filter_map(|s| {
                let row = self.rows.iter().find(|r| r.id == s.id)?;
                let asked = self.asked.iter().find(|a| a.punch_id == s.id);
                Some(Stay { row, s, asked })
            })
            .collect()
    }
}

/// Everyone's record (or one person's) from one day to another, both included.
async fn books(db: &Db, user: Option<&str>, from: &str, to: &str) -> Result<HashMap<String, Book>> {
    let mine = |col: &str| user.map(|_| format!(" AND {col} = ?")).unwrap_or_default();
    let q = db.sql(&format!("{ROW} AND p.day >= ? AND p.day <= ?{} ORDER BY p.made_at", mine("p.user_id")));
    let mut q = sqlx::query_as::<_, Row>(&q).bind(from).bind(to);
    let qa = db.sql(&format!(
        "SELECT user_id, punch_id, left_at, reason, created_at FROM attendance_requests WHERE status = 'open' AND deleted_at IS NULL{} ORDER BY created_at DESC",
        mine("user_id")
    ));
    let mut qa = sqlx::query_as::<_, Request>(&qa);
    if let Some(u) = user {
        (q, qa) = (q.bind(u), qa.bind(u));
    }
    let mut out: HashMap<String, Book> = HashMap::new();
    for r in q.fetch_all(db.pool()).await? {
        out.entry(r.user_id.clone()).or_default().rows.push(r);
    }
    for a in qa.fetch_all(db.pool()).await? {
        out.entry(a.user_id.clone()).or_default().asked.push(a);
    }
    Ok(out)
}

/// Only one at a time writes a person's record, on both databases: the first line takes this row until the end of the
/// transaction.
async fn hold(tx: &mut Tx, user_id: &str) -> Result<()> {
    tx.next_number("attendance.hold", user_id, "").await.map(|_| ())
}

/// The check-ins nobody has closed. `user`: only theirs.
async fn open_rows(tx: &mut Tx, user: Option<&str>) -> Result<Vec<Row>> {
    let q = tx.sql(&format!(
        "{ROW} AND p.kind = 'in' AND NOT EXISTS (SELECT 1 FROM attendance_punches o WHERE o.pairs_with = p.id AND o.kind = 'out' AND o.deleted_at IS NULL){} ORDER BY p.at",
        if user.is_some() { " AND p.user_id = ?" } else { "" }
    ));
    let mut q = sqlx::query_as::<_, Row>(&q);
    if let Some(u) = user {
        q = q.bind(u);
    }
    Ok(q.fetch_all(&mut *tx.tx).await?)
}

async fn paired(tx: &mut Tx, punch_id: &str) -> Result<Vec<Row>> {
    let q = tx.sql(&format!("{ROW} AND (p.id = ? OR p.pairs_with = ?) ORDER BY p.made_at"));
    Ok(sqlx::query_as(&q).bind(punch_id).bind(punch_id).fetch_all(&mut *tx.tx).await?)
}

#[derive(Default)]
struct Line<'a> {
    user: &'a str,
    clinic: &'a str,
    day: &'a str,
    kind: &'a str,
    at: Option<i64>,
    made_at: i64,
    source: &'a str,
    pairs_with: Option<&'a str>,
    shift: Option<&'a Shift>,
    overtime_min: i64,
    fix: Option<(&'a Fix, i64)>,
    reason: Option<&'a str>,
    by: Option<&'a str>,
}

async fn write(tx: &mut Tx, l: Line<'_>) -> Result<String> {
    let id = new_id();
    let shift = l.shift.map(|s| json!(s).to_string());
    insert(
        tx,
        "attendance_punches",
        &id,
        &[
            ("user_id", V::T(Some(l.user))),
            ("clinic_id", V::T(Some(l.clinic))),
            ("day", V::T(Some(l.day))),
            ("kind", V::T(Some(l.kind))),
            ("at", V::N(l.at)),
            ("made_at", V::N(Some(l.made_at))),
            ("source", V::T(Some(l.source))),
            ("pairs_with", V::T(l.pairs_with)),
            ("shift", V::T(shift.as_deref())),
            ("overtime_min", V::N(Some(l.overtime_min))),
            ("distance_m", V::N(l.fix.map(|f| f.1))),
            ("accuracy_m", V::N(l.fix.map(|f| f.0.accuracy_m()))),
            ("device", V::T(l.fix.map(|f| f.0.device.as_str()).filter(|d| !d.is_empty()))),
            ("reason", V::T(l.reason)),
            ("by_user", V::T(l.by)),
        ],
    )
    .await?;
    // The exact point goes to the row only, never to the change log: there it would outlive the 90 days.
    if let Some(p) = l.fix.and_then(|f| f.0.point()) {
        let q = tx.sql("UPDATE attendance_punches SET lat_e7 = ?, lng_e7 = ? WHERE id = ?");
        sqlx::query(&q).bind(p.lat_e7).bind(p.lng_e7).bind(&id).execute(&mut *tx.tx).await?;
    }
    Ok(id)
}

// ---------------------------------------------------------------- Check in and Check out

/// Where the phone says it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Fix {
    pub lat: f64,
    pub lng: f64,
    pub accuracy: f64,
    /// Seconds since the phone found it.
    pub age_s: i64,
    /// A name this browser or app made up for itself, to notice a new phone.
    pub device: String,
}

impl Fix {
    fn point(&self) -> Option<Point> {
        Point::from_degrees(self.lat, self.lng)
    }
    fn accuracy_m(&self) -> i64 {
        // A missing or broken accuracy proves nothing.
        if self.accuracy.is_finite() && self.accuracy > 0.0 { self.accuracy.ceil().min(1e9) as i64 } else { 1_000_000 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Press {
    In,
    Out,
    Stay,
}

impl Press {
    fn word(self) -> &'static str {
        match self {
            Press::In => "in",
            Press::Out => "out",
            Press::Stay => "stay",
        }
    }
}

/// What came of pressing the button. Being outside is an answer, not an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Answer {
    pub ok: bool,
    /// outside | weak
    pub why: Option<&'static str>,
    pub clinic: String,
    pub distance_m: i64,
    pub radius_m: i64,
    pub accuracy_m: i64,
}

/// Check in, Check out or Still working, from the person's own phone.
pub async fn press(db: &Db, user_id: &str, what: Press, fix: &Fix, now: i64) -> Result<Answer> {
    let office = Office::load(db, Some(user_id)).await?;
    let p = office.person(user_id)?;
    if !p.applies(&office.rules) {
        return bad("Your clinic does not keep attendance for you");
    }
    let Some(point) = fix.point().filter(|_| fix.device.len() <= 64) else { return bad("Your phone did not send a place. Try again.") };
    if !(0..=OLDEST_FIX_S).contains(&fix.age_s) {
        return bad("Your phone sent an old place. Try again.");
    }
    let places = office.places(p);
    let Some(found) = rules::locate(&places, point, fix.accuracy_m()) else { return bad("Attendance is not turned on for your clinic yet") };
    let (why, place, distance_m) = match found {
        Where::Inside { place, distance_m } => (None, place, distance_m),
        Where::Outside { place, distance_m } => (Some("outside"), place, distance_m),
        Where::Weak { place, distance_m } => (Some("weak"), place, distance_m),
    };
    let clinic = place.clinic_id.as_str();
    let answer = Answer { ok: why.is_none(), why, clinic: office.clinic_name(clinic), distance_m, radius_m: place.radius_m, accuracy_m: fix.accuracy_m() };
    let mut tx = db.begin().await?;
    hold(&mut tx, user_id).await?;
    let open = open_rows(&mut tx, Some(user_id)).await?.pop();
    match (what, &open) {
        (Press::In, Some(o)) => return Err(StoreError::Conflict(format!("You are already checked in since {}", clock(o.at.unwrap_or(o.made_at))))),
        (Press::Out | Press::Stay, None) => return Err(StoreError::Conflict("You are not checked in".into())),
        _ => {}
    }
    if let Some(why) = why {
        let day = open.as_ref().map(|o| o.day.clone()).unwrap_or_else(|| day_of(now));
        let cols = [
            ("user_id", V::T(Some(user_id))),
            ("clinic_id", V::T(Some(clinic))),
            ("day", V::T(Some(&day))),
            ("kind", V::T(Some(what.word()))),
            ("at", V::N(Some(now))),
            ("distance_m", V::N(Some(distance_m))),
            ("accuracy_m", V::N(Some(fix.accuracy_m()))),
            ("why", V::T(Some(why))),
        ];
        insert(&mut tx, "attendance_refusals", &new_id(), &cols).await?;
        tx.commit().await?;
        return Ok(answer);
    }
    let line = Line { user: user_id, clinic, made_at: now, source: "phone", fix: Some((fix, distance_m)), by: Some(user_id), ..Line::default() };
    enter(&mut tx, &office, p, open, line, what, now).await?;
    tx.commit().await?;
    Ok(answer)
}

/// Write the line. `open`: the check-in still open, which must be there for Out and Stay.
async fn enter(tx: &mut Tx, office: &Office, p: &Person, open: Option<Row>, line: Line<'_>, what: Press, now: i64) -> Result<()> {
    match open {
        None => {
            // After midnight in a shift that began the evening before: that is the day it counts for.
            let (today, before) = (day_of(now), shift_day(&day_of(now), -1));
            let last_night = office.shift(p, &before);
            let night = last_night.is_for_day_before((now - day_ms(&today)) / MINUTE);
            let (day, shift) = if night { (before, last_night) } else { (today.clone(), office.shift(p, &today)) };
            write(tx, Line { day: &day, kind: "in", at: Some(now), shift: Some(&shift), ..line }).await?;
        }
        Some(o) => {
            let mut at = now;
            if what == Press::Stay {
                let kept = paired(tx, &o.id).await?;
                let until = kept.iter().filter(|r| r.kind == "stay").filter_map(|r| r.at).max();
                let limit = rules::limit(&office.rules, o.at.unwrap_or(o.made_at), o.shift_end(), until);
                if now < limit.close_at - office.rules.close_after_hours * HOUR {
                    return Err(StoreError::Conflict(format!("You can already work until {}", clock(limit.close_at))));
                }
                at = limit.close_at.max(now) + STAY_MS;
            }
            write(tx, Line { day: &o.day, kind: what.word(), at: Some(at), pairs_with: Some(&o.id), ..line }).await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- the screen at the desk, for those without a phone

/// Wrong PINs before a person's PIN stops working for a while.
const PIN_TRIES: i64 = 5;
const PIN_REST_MS: i64 = 10 * MINUTE;

/// Someone on the attendance screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AtScreen {
    pub id: String,
    pub name: String,
    pub role: &'static str,
    /// Checked in since.
    pub since: Option<i64>,
}

async fn pins(db: &Db) -> Result<HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, pin_hash FROM staff_pins WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
    Ok(rows.into_iter().collect())
}

/// Who may use the screen of a clinic: they work there, check in, and have a PIN.
fn uses_screen(office: &Office, p: &Person, clinic: &str) -> bool {
    p.active && p.applies(&office.rules) && p.clinics.iter().any(|c| c == clinic)
}

fn screen_on(office: &Office, clinic: &str) -> Result<()> {
    if office.clinics.get(clinic).is_some_and(|c| c.on) { Ok(()) } else { bad("Attendance is not turned on for this clinic yet") }
}

pub async fn at_screen(db: &Db, clinic: &str) -> Result<Vec<AtScreen>> {
    let office = Office::load(db, None).await?;
    screen_on(&office, clinic)?;
    let pins = pins(db).await?;
    let mut tx = db.begin().await?;
    let open = open_rows(&mut tx, None).await?;
    tx.commit().await?;
    let since = |id: &str| open.iter().find(|o| o.user_id == id).map(|o| o.at.unwrap_or(o.made_at));
    let list = office.people.iter().filter(|p| pins.contains_key(&p.id) && uses_screen(&office, p, clinic));
    Ok(list.map(|p| AtScreen { id: p.id.clone(), name: p.name.clone(), role: p.role(), since: since(&p.id) }).collect())
}

/// Check in or Check out with a PIN on a screen paired with a clinic. The screen stays there, so no place is asked.
pub async fn press_at_screen(db: &Db, clinic: &str, user_id: &str, pin: &str, what: Press, now: i64) -> Result<()> {
    if what == Press::Stay {
        return bad("Check out when you leave");
    }
    let office = Office::load(db, Some(user_id)).await?;
    screen_on(&office, clinic)?;
    let p = office.person(user_id)?;
    let hash = pins(db).await?.remove(user_id).filter(|_| uses_screen(&office, p, clinic)).ok_or(StoreError::NotFound)?;
    // The try is counted before the PIN is looked at, so many at once do not get more of them.
    let mut tx = db.begin().await?;
    hold(&mut tx, user_id).await?;
    let q = tx.sql("SELECT fails, locked_until FROM pin_tries WHERE id = ?");
    let (fails, until): (i64, i64) = sqlx::query_as(&q).bind(user_id).fetch_optional(&mut *tx.tx).await?.unwrap_or_default();
    if until > now {
        return Err(StoreError::Conflict(format!("Too many wrong PINs. Try again at {}, or ask your manager for a new PIN.", clock(until + MINUTE))));
    }
    let fails = if until > 0 { 1 } else { fails + 1 };
    let until = if fails >= PIN_TRIES { now + PIN_REST_MS } else { 0 };
    set_tries(&mut tx, user_id, fails, until).await?;
    tx.commit().await?;
    if !verify_password(pin, &hash) {
        return bad("That PIN is not right");
    }
    let mut tx = db.begin().await?;
    hold(&mut tx, user_id).await?;
    set_tries(&mut tx, user_id, 0, 0).await?;
    let open = open_rows(&mut tx, Some(user_id)).await?.pop();
    match (what, &open) {
        (Press::In, Some(o)) => return Err(StoreError::Conflict(format!("You are already checked in since {}", clock(o.at.unwrap_or(o.made_at))))),
        (Press::Out, None) => return Err(StoreError::Conflict("You are not checked in".into())),
        _ => {}
    }
    let line = Line { user: user_id, clinic, made_at: now, source: "screen", by: Some(user_id), ..Line::default() };
    enter(&mut tx, &office, p, open, line, what, now).await?;
    tx.commit().await
}

async fn set_tries(tx: &mut Tx, user_id: &str, fails: i64, until: i64) -> Result<()> {
    let q = tx.sql(
        "INSERT INTO pin_tries (id, fails, locked_until) VALUES (?, ?, ?) ON CONFLICT (id) DO UPDATE SET fails = excluded.fails, locked_until = excluded.locked_until",
    );
    sqlx::query(&q).bind(user_id).bind(fails).bind(until).execute(&mut *tx.tx).await?;
    Ok(())
}

/// A new PIN for someone (`on`), told once to the manager who asked; or none, and they are off the screen.
pub async fn set_pin(db: &Db, scope: &Scope, user_id: &str, on: bool) -> Result<Option<String>> {
    let office = Office::load(db, Some(user_id)).await?;
    let p = office.person(user_id)?;
    if !p.clinics.iter().any(|c| scope.clinic(c)) {
        return Err(StoreError::NotFound);
    }
    if on && !(p.active && p.applies(&office.rules)) {
        return bad("Turn on Checks in and out for them first");
    }
    let pin = loop {
        let n = format!("{:04}", rand::random::<u16>() % 10_000);
        // Not 0000, nor 1234: the first ones anybody tries.
        let (a, b) = (n.as_bytes(), |i: usize, by: u8| n.as_bytes()[i].wrapping_add(by));
        if !(1..4).all(|i| a[i] == a[0]) && !(1..4).all(|i| a[i] == b(i - 1, 1)) {
            break n;
        }
    };
    let hash = if on { hash_password(&pin)? } else { String::new() };
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql(
        "INSERT INTO staff_pins (id, pin_hash, version, updated_at, updated_by_device, deleted_at) VALUES (?, ?, 1, ?, ?, ?) \
         ON CONFLICT (id) DO UPDATE SET pin_hash = excluded.pin_hash, version = staff_pins.version + 1, updated_at = excluded.updated_at, \
         updated_by_device = excluded.updated_by_device, deleted_at = excluded.deleted_at",
    );
    sqlx::query(&q).bind(user_id).bind(hash).bind(hlc).bind(dev).bind((!on).then(crate::now_ms)).execute(&mut *tx.tx).await?;
    // Never the PIN itself.
    tx.log("staff_pins", user_id, if on { "upsert" } else { "delete" }, &json!({"pin": if on { "changed" } else { "removed" }})).await?;
    set_tries(&mut tx, user_id, 0, 0).await?;
    tx.commit().await?;
    Ok(on.then_some(pin))
}

// ---------------------------------------------------------------- what a person sees of their own

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub start: i64,
    pub end: Option<i64>,
    pub closed: bool,
    pub closed_by: Option<Source>,
    pub review: Option<Review>,
    pub overtime_min: i64,
    /// Asked for a correction: the time they say they left.
    pub says: Option<i64>,
}

impl SessionInfo {
    fn of(s: &Stay<'_>) -> SessionInfo {
        SessionInfo {
            id: s.s.id.clone(),
            start: s.s.start,
            end: s.s.end,
            closed: s.s.closed,
            closed_by: s.s.closed_by,
            review: s.s.review,
            overtime_min: s.s.overtime_min,
            says: s.asked.map(|a| a.left_at),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DayInfo {
    pub day: String,
    pub status: Status,
    pub late_min: i64,
    pub worked_min: i64,
    pub overtime_min: i64,
    /// Why the clinic was closed, the holiday, or the kind of leave.
    pub note: Option<String>,
    /// Half days worked, on leave with pay, and without pay (absent, or leave without pay): what salary counts.
    pub worked_halves: i64,
    pub leave_halves: i64,
    pub unpaid_halves: i64,
    pub sessions: Vec<SessionInfo>,
}

fn day_info(office: &Office, p: &Person, book: Option<&Book>, day: &str, now: i64) -> DayInfo {
    let all = book.map(Book::stays).unwrap_or_default();
    let stays: Vec<&Stay> = all.iter().filter(|s| s.row.day == day).collect();
    let shift = stays.first().map(|s| s.row.shift()).unwrap_or_default();
    let sessions: Vec<Session> = stays.iter().map(|s| s.s.clone()).collect();
    let d = rules::day(&shift, day_ms(day), &sessions);
    let status = if stays.is_empty() {
        office.empty_day(p, day, now)
    } else if stays.iter().any(|s| s.waits()) {
        Status::Review
    } else {
        d.status
    };
    let away = p.away(day);
    let half_leave = away.is_some_and(|l| l.is_half == 1) && !office.free(p, day);
    // With half a day of leave nobody can tell which half: they are not late.
    let (status, late_min) = match status {
        Status::Late if half_leave => (Status::Present, 0),
        s if half_leave => (s, 0),
        s => (s, d.late_min),
    };
    let worked = match status {
        Status::In | Status::Present | Status::Late | Status::Review => 2,
        Status::Half => 1,
        _ => 0,
    };
    let worked = if half_leave { worked.min(1) } else { worked };
    let leave = if half_leave { 1 } else { 2 * i64::from(status == Status::Leave) };
    let missing = match status {
        Status::Half | Status::Absent if !office.free(p, day) => 2 - worked - leave,
        _ => 0,
    };
    let paid = away.is_none_or(|l| l.is_paid == 1);
    let note = match status {
        Status::Off if !p.off(day) => office.closed_on(p, day).map(Into::into),
        Status::Holiday => office.holiday(p, day).map(Into::into),
        Status::Leave => away.and_then(|l| l.name.clone()),
        _ if half_leave => away.and_then(|l| l.name.as_ref()).map(|n| format!("Half a day of leave ({n})")),
        _ => None,
    };
    DayInfo {
        day: day.into(),
        status,
        late_min,
        worked_min: d.worked_min,
        overtime_min: d.overtime_min,
        note,
        worked_halves: worked,
        leave_halves: if paid { leave } else { 0 },
        unpaid_halves: missing + if paid { 0 } else { leave },
        sessions: stays.iter().map(|s| SessionInfo::of(s)).collect(),
    }
}

/// The days of a month `YYYY-MM`.
pub(super) fn month_days(month: &str) -> Result<Vec<String>> {
    let first = format!("{month}-01");
    if month.len() != 7 || day_ms(&first) == 0 {
        return bad("Pick a month");
    }
    Ok((0..31).filter_map(|n| add_days(&first, n)).filter(|d| d.starts_with(month)).collect())
}

/// The check-in that is open now.
#[derive(Debug, Clone, Serialize)]
pub struct Open {
    pub id: String,
    pub start: i64,
    pub clinic: String,
    pub distance_m: Option<i64>,
    pub radius_m: Option<i64>,
    /// The shift has ended (and any extra time with it).
    pub ended: bool,
    pub shift_end: Option<i64>,
    pub stay_until: Option<i64>,
    pub close_at: i64,
    pub says: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Mine {
    /// Does this person check in, and can they?
    pub applies: bool,
    pub ready: bool,
    pub now: i64,
    /// "Day shift, 09:00 to 17:00".
    pub shift: String,
    /// They should be here now and have not checked in.
    pub due: bool,
    pub open: Option<Open>,
    /// The last one finished today.
    pub last: Option<SessionInfo>,
    pub today_min: i64,
    /// Days worked in the month, in halves.
    pub half_days: i64,
    pub late_days: i64,
    /// Newest first, up to today.
    pub days: Vec<DayInfo>,
    /// Today and the six days after it: the shift, or why there is none.
    pub week: Vec<Ahead>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Ahead {
    pub day: String,
    pub what: String,
}

/// What someone has on a day to come: "Morning, 08:00 to 14:00", "Weekly off", "Onam".
fn ahead(office: &Office, p: &Person, day: &str) -> String {
    let s = office.shift(p, day);
    let leave = p.away(day).map(|l| l.name.clone().unwrap_or_else(|| "Leave".into()));
    if p.off(day) {
        if p.roster.contains_key(day) { "Day off".into() } else { "Weekly off".into() }
    } else if let Some(h) = office.holiday(p, day).or_else(|| office.closed_on(p, day)) {
        h.into()
    } else if let Some(l) = leave.as_ref().filter(|_| s.parts.is_empty()) {
        l.clone()
    } else if s.parts.is_empty() {
        String::new()
    } else {
        let half = leave.map(|l| format!(", half a day of leave ({l})")).unwrap_or_default();
        format!("{}, {}{half}", s.name, times(&s.parts))
    }
}

pub async fn mine(db: &Db, user_id: &str, month: &str, now: i64) -> Result<Mine> {
    let office = Office::load(db, Some(user_id)).await?;
    let p = office.person(user_id)?;
    let today = day_of(now);
    let days = month_days(month)?;
    let (from, to) = (shift_day(&today, -2).min(days[0].clone()), today.clone().max(days[days.len() - 1].clone()));
    let books = books(db, Some(user_id), &from, &to).await?;
    let book = books.get(user_id);
    let stays = book.map(Book::stays).unwrap_or_default();
    let open = stays.iter().rev().find(|s| !s.s.closed).map(|s| {
        let limit = rules::limit(&office.rules, s.s.start, s.row.shift_end(), s.s.stay_until);
        Open {
            id: s.s.id.clone(),
            start: s.s.start,
            clinic: office.clinic_name(&s.row.clinic_id),
            distance_m: s.row.distance_m,
            radius_m: office.clinics.get(&s.row.clinic_id).and_then(|c| c.place.as_ref()).map(|p| p.radius_m),
            ended: now >= limit.close_at - office.rules.close_after_hours * HOUR,
            shift_end: s.row.shift_end(),
            stay_until: s.s.stay_until,
            close_at: limit.close_at,
            says: s.asked.map(|a| a.left_at),
        }
    });
    let ended_today = |s: &&Stay| s.s.closed && s.s.end.unwrap_or(s.s.start) >= day_ms(&today);
    let last = stays.iter().rev().find(ended_today).map(SessionInfo::of);
    let today_min = stays.iter().filter(|s| ended_today(s)).map(|s| s.s.minutes()).sum();
    let mut list: Vec<DayInfo> = days.iter().filter(|d| **d <= today).map(|d| day_info(&office, p, book, d, now)).collect();
    list.reverse();
    let s = office.shift(p, &today);
    let shift = match p.assigned(&today) {
        _ if p.off(&today) => format!("{} today", ahead(&office, p, &today)),
        _ if s.parts.is_empty() && (office.holiday(p, &today).is_some() || p.away(&today).is_some()) => format!("{} today", ahead(&office, p, &today)),
        Some(_) if !s.parts.is_empty() => format!("{} shift, {}", s.name, times(&s.parts)),
        _ => String::new(),
    };
    let from = s.parts.first().map(|p| day_ms(&today) + p.start * MINUTE - HOUR / 2);
    let here = open.is_some() || stays.iter().any(|x| x.row.day == today);
    let due = !here
        && p.applies(&office.rules)
        && !office.places(p).is_empty()
        && office.closed_on(p, &today).is_none()
        && p.away(&today).is_none()
        && from.is_some_and(|f| now >= f)
        && s.end_for(day_ms(&today), now).is_some_and(|e| now < e);
    Ok(Mine {
        applies: p.applies(&office.rules),
        ready: !office.places(p).is_empty(),
        now,
        shift,
        due,
        open,
        last,
        today_min,
        half_days: list.iter().map(|d| d.worked_halves).sum(),
        late_days: list.iter().filter(|d| d.late_min > 0).count() as i64,
        days: list,
        week: (0..7).map(|n| shift_day(&today, n)).map(|day| Ahead { what: ahead(&office, p, &day), day }).collect(),
    })
}

/// "I left at 18:20": sent to the manager. Asking again replaces what was said.
pub async fn ask_correction(db: &Db, user_id: &str, punch_id: &str, left_at: &str, reason: &str, now: i64) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() || reason.chars().count() > 300 {
        return bad("Say what happened, in up to 300 letters");
    }
    let mut tx = db.begin().await?;
    hold(&mut tx, user_id).await?;
    let rows = paired(&mut tx, punch_id).await?;
    let checked_in = rows.iter().find(|r| r.id == punch_id && r.kind == "in" && r.user_id == user_id).ok_or(StoreError::NotFound)?;
    if rows.iter().any(|r| r.kind == "out" && r.source == "manager") {
        return Err(StoreError::Conflict("Your manager has already decided this. Please talk to them.".into()));
    }
    let checked_in = (checked_in.day.clone(), checked_in.clinic_id.clone(), checked_in.at.unwrap_or(checked_in.made_at));
    check_open(&mut tx, &checked_in.0).await?;
    let start = checked_in.2;
    let left = left_time(&checked_in.0, left_at, start, now)?;
    let waiting: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT id FROM attendance_requests WHERE punch_id = ? AND status = 'open' AND deleted_at IS NULL"))
            .bind(punch_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
    if let Some(id) = waiting {
        let (hlc, dev) = (tx.hlc(), tx.device());
        let q = tx.sql("UPDATE attendance_requests SET left_at = ?, reason = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
        sqlx::query(&q).bind(left).bind(reason).bind(hlc).bind(dev).bind(&id).execute(&mut *tx.tx).await?;
        tx.log("attendance_requests", &id, "update", &json!({"left": clock(left), "reason": reason})).await?;
        return tx.commit().await;
    }
    let cols = [
        ("user_id", V::T(Some(user_id))),
        ("clinic_id", V::T(Some(&checked_in.1))),
        ("punch_id", V::T(Some(punch_id))),
        ("left_at", V::N(Some(left))),
        ("reason", V::T(Some(reason))),
        ("status", V::T(Some("open"))),
        ("created_at", V::N(Some(now))),
    ];
    insert(&mut tx, "attendance_requests", &new_id(), &cols).await?;
    let name: String = sqlx::query_scalar(&tx.sql("SELECT name FROM users WHERE id = ?")).bind(user_id).fetch_one(&mut *tx.tx).await?;
    let body = format!("{name} says they left at {} on {}: {reason}", clock(left), short_day(&checked_in.0));
    let bosses = [Role::CompanyAdmin, Role::ClinicAdmin];
    notifications::notify_clinic(&mut tx, &bosses, &checked_in.1, Some(user_id), "attendance.request", "Attendance to review", &body, "/staff").await?;
    tx.commit().await
}

/// A leaving time someone typed: after they came, within a day, and not still to come.
fn left_time(day: &str, t: &str, start: i64, now: i64) -> Result<i64> {
    let left = time_on(day, t, Some(start))?;
    if left > now {
        return bad(format!("The time they left is after they came ({}) and not later than now", clock(start)));
    }
    if left - start >= 24 * HOUR {
        return bad("That is more than a day after they came");
    }
    Ok(left)
}

/// "24 Dec".
pub fn short_day(day: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m = day.get(5..7).and_then(|m| m.parse::<usize>().ok()).and_then(|m| M.get(m.wrapping_sub(1)));
    match (m, day.get(8..10)) {
        (Some(m), Some(d)) => format!("{} {m}", d.trim_start_matches('0')),
        _ => day.into(),
    }
}

// ---------------------------------------------------------------- the manager

#[derive(Debug, Clone, Serialize)]
pub struct ToReview {
    pub session: String,
    pub user_id: String,
    pub name: String,
    pub day: String,
    pub why: Option<Review>,
    pub end: Option<i64>,
    pub says: Option<i64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonToday {
    pub id: String,
    pub name: String,
    pub role: &'static str,
    /// Shown when the manager has several clinics.
    pub clinic: String,
    /// in | gone | absent | leave | holiday | off | later (the shift has not begun) | none
    pub state: &'static str,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub late_min: i64,
    /// The open check-in.
    pub session: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Today {
    pub day: String,
    pub review: Vec<ToReview>,
    pub people: Vec<PersonToday>,
}

fn waiting(office: &Office, books: &HashMap<String, Book>, scope: &Scope) -> Vec<ToReview> {
    let mut out: Vec<ToReview> = vec![];
    for p in &office.people {
        for s in books.get(&p.id).map(Book::stays).unwrap_or_default().iter().filter(|s| s.waits() && scope.clinic(&s.row.clinic_id)) {
            out.push(ToReview {
                session: s.s.id.clone(),
                user_id: p.id.clone(),
                name: p.name.clone(),
                day: s.row.day.clone(),
                why: s.s.review,
                end: s.s.end,
                says: s.asked.map(|a| a.left_at),
                reason: s.asked.map(|a| a.reason.clone()),
            });
        }
    }
    out.sort_by(|a, b| (&b.day, &a.name, &a.session).cmp(&(&a.day, &b.name, &b.session)));
    out
}

/// Staff › Today.
pub async fn today(db: &Db, scope: &Scope, now: i64) -> Result<Today> {
    let office = Office::load(db, None).await?;
    let day = day_of(now);
    let books = books(db, None, &shift_day(&day, -LOOK_BACK_DAYS), &day).await?;
    let midnight = day_ms(&day);
    let mut people: Vec<PersonToday> = vec![];
    for p in office.people.iter().filter(|p| p.active && p.applies(&office.rules)) {
        let Some(home) = p.clinics.iter().find(|c| scope.clinic(c)) else { continue };
        let book = books.get(&p.id);
        let stays = book.map(Book::stays).unwrap_or_default();
        let info = day_info(&office, p, book, &day, now);
        let open = stays.iter().rev().find(|s| !s.s.closed);
        // Gone home today, or this morning after a night.
        let gone = stays.iter().rev().find(|s| s.s.closed && s.s.end.unwrap_or(s.s.start) >= midnight);
        let shown = open.or(gone);
        let state = match (&open, &gone, info.status) {
            (Some(_), _, _) => "in",
            (_, Some(_), _) => "gone",
            (_, _, Status::Off) => "off",
            (_, _, Status::Holiday) => "holiday",
            (_, _, Status::Leave) => "leave",
            _ if office.not_come(p, &day, now) => "absent",
            _ if !office.shift(p, &day).parts.is_empty() => "later",
            _ => "none",
        };
        let first = stays.iter().find(|s| shown.is_some_and(|x| x.row.day == s.row.day));
        people.push(PersonToday {
            id: p.id.clone(),
            name: p.name.clone(),
            role: p.role(),
            clinic: office.clinic_name(home),
            state,
            start: first.map(|s| s.s.start),
            end: shown.and_then(|s| s.s.end),
            late_min: info.late_min,
            session: open.filter(|s| scope.clinic(&s.row.clinic_id)).map(|s| s.s.id.clone()),
            note: info.note,
        });
    }
    let order = |s: &str| ["absent", "in", "gone", "later", "leave", "holiday", "off", "none"].iter().position(|x| *x == s);
    people.sort_by_key(|p| (order(p.state), p.late_min == 0));
    Ok(Today { day, review: waiting(&office, &books, scope), people })
}

/// How many days wait for this manager: the number in the menu.
pub async fn review_count(db: &Db, scope: &Scope, now: i64) -> Result<i64> {
    let today = day_of(now);
    let (office, books) = (Office::load(db, None).await?, books(db, None, &shift_day(&today, -LOOK_BACK_DAYS), &today).await?);
    Ok(waiting(&office, &books, scope).len() as i64)
}

#[derive(Debug, Clone, Serialize)]
pub struct MonthRow {
    pub id: String,
    pub name: String,
    pub role: &'static str,
    pub half_days: i64,
    /// With pay.
    pub leave_halves: i64,
    pub late_days: i64,
    pub worked_min: i64,
    pub overtime_min: i64,
    /// How often the system had to check them out.
    pub forgot: i64,
    pub days: Vec<DayInfo>,
}

/// Staff › Month: a row for each person, up to today.
pub async fn month(db: &Db, scope: &Scope, month: &str, now: i64) -> Result<Vec<MonthRow>> {
    sheet(db, scope, &month_days(month)?, now).await
}

/// A row for each person over these days (at least one, in order), up to today.
async fn sheet(db: &Db, scope: &Scope, days: &[String], now: i64) -> Result<Vec<MonthRow>> {
    let today = day_of(now);
    let office = Office::load(db, None).await?;
    let books = books(db, None, &days[0], &days[days.len() - 1]).await?;
    let mut out = vec![];
    for p in office.people.iter().filter(|p| p.clinics.iter().any(|c| scope.clinic(c))) {
        let book = books.get(&p.id).filter(|b| !b.rows.is_empty());
        // Someone who left stays in the months they worked.
        if book.is_none() && !(p.active && p.applies(&office.rules)) {
            continue;
        }
        let list: Vec<DayInfo> = days.iter().filter(|d| **d <= today).map(|d| day_info(&office, p, book, d, now)).collect();
        out.push(MonthRow {
            id: p.id.clone(),
            name: p.name.clone(),
            role: p.role(),
            half_days: list.iter().map(|d| d.worked_halves).sum(),
            leave_halves: list.iter().map(|d| d.leave_halves).sum(),
            late_days: list.iter().filter(|d| d.late_min > 0).count() as i64,
            worked_min: list.iter().map(|d| d.worked_min).sum(),
            overtime_min: list.iter().map(|d| d.overtime_min).sum(),
            forgot: book.map(|b| b.rows.iter().filter(|r| r.kind == "out" && r.source == "system").count()).unwrap_or(0) as i64,
            days: list,
        });
    }
    Ok(out)
}

/// Reports › Attendance: each person's days and hours in a period of at most a year.
pub async fn report(db: &Db, scope: &Scope, from: &str, to: &str, clinic: Option<&str>, now: i64) -> Result<Table> {
    let clinic = clinic.filter(|c| !c.is_empty());
    let p = super::reports::Period::new(from, to, clinic, &None)?;
    let scope = match clinic {
        Some(c) if !scope.clinic(c) => return Err(StoreError::NotFound),
        Some(c) => Scope { all: false, clinics: vec![c.into()], company_admin: false },
        None => scope.clone(),
    };
    let mut days = vec![p.from.clone()];
    while days[days.len() - 1] < p.to {
        let Some(next) = add_days(&days[days.len() - 1], 1) else { break };
        days.push(next);
    }
    let hours = |min: i64| format!("{:.1}", min as f64 / 60.0);
    let rows = sheet(db, &scope, &days, now)
        .await?
        .into_iter()
        .map(|r| {
            let count = |s: &[Status]| r.days.iter().filter(|d| s.contains(&d.status)).count() as i64;
            vec![
                r.name.clone().into(),
                r.role.to_string().into(),
                count(&[Status::In, Status::Present, Status::Late, Status::Review]).into(),
                count(&[Status::Half]).into(),
                count(&[Status::Absent]).into(),
                halves_text(r.days.iter().map(|d| if d.status == Status::Leave { 2 } else { d.leave_halves }).sum()).into(),
                r.late_days.into(),
                hours(r.worked_min).into(),
                hours(r.overtime_min).into(),
                r.forgot.into(),
                count(&[Status::Review]).into(),
            ]
        })
        .collect();
    let columns = [
        ("Name", Show::Text),
        ("Role", Show::Text),
        ("Full days", Show::Number),
        ("Half days", Show::Number),
        ("Absent", Show::Number),
        ("Leave", Show::Text),
        ("Late", Show::Number),
        ("Hours", Show::Text),
        ("Overtime hours", Show::Text),
        ("Forgot to check out", Show::Number),
        ("To review", Show::Number),
    ];
    Ok(Table::new(&columns, rows, "Up to today. Days still to review count as full days until a manager decides."))
}

/// "1.5" from 3 half days.
pub fn halves_text(halves: i64) -> String {
    if halves % 2 == 0 { (halves / 2).to_string() } else { format!("{}.5", halves / 2) }
}

// ---------------------------------------------------------------- for leave, roster and salary

/// A month whose salary is approved does not change any more.
fn lock_key(month: &str) -> String {
    format!("hrm.locked.{month}")
}

pub(super) async fn check_open(tx: &mut Tx, day: &str) -> Result<()> {
    let month = day.get(..7).unwrap_or(day);
    if tx.setting(&lock_key(month)).await?.as_deref() == Some("yes") {
        return Err(StoreError::Conflict(format!("The salary for {} is approved, so its days cannot change. Cancel the salary first.", month_words(month))));
    }
    Ok(())
}

pub(super) async fn lock(tx: &mut Tx, month: &str, on: bool) -> Result<()> {
    tx.set_setting(&lock_key(month), if on { "yes" } else { "no" }).await
}

/// "December 2026".
pub fn month_words(month: &str) -> String {
    const M: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let name = month.get(5..7).and_then(|m| m.parse::<usize>().ok()).and_then(|m| M.get(m.wrapping_sub(1)));
    name.map(|n| format!("{n} {}", &month[..4])).unwrap_or_else(|| month.into())
}

/// What salary needs about someone's month.
pub(super) struct PersonMonth {
    pub id: String,
    pub name: String,
    pub role: &'static str,
    pub clinic: Option<String>,
    pub active: bool,
    /// Does this person check in? If not, only leave takes anything off.
    pub applies: bool,
    pub days: Vec<DayInfo>,
}

pub(super) async fn everyone(db: &Db, month: &str, now: i64) -> Result<Vec<PersonMonth>> {
    let (days, today) = (month_days(month)?, day_of(now));
    let office = Office::load(db, None).await?;
    let books = books(db, None, &days[0], &days[days.len() - 1]).await?;
    Ok(office
        .people
        .iter()
        .map(|p| PersonMonth {
            id: p.id.clone(),
            name: p.name.clone(),
            role: p.role(),
            clinic: p.clinics.first().cloned(),
            active: p.active,
            applies: p.applies(&office.rules),
            days: days.iter().filter(|d| **d <= today).map(|d| day_info(&office, p, books.get(&p.id), d, now)).collect(),
        })
        .collect())
}

/// Half days of leave these days cost: days off, holidays and closed days do not count. By year.
pub(super) async fn leave_cost(db: &Db, user_id: &str, from: &str, to: &str, half: bool) -> Result<BTreeMap<String, i64>> {
    let office = Office::load(db, Some(user_id)).await?;
    let p = office.person(user_id)?;
    let mut out = BTreeMap::new();
    let mut day = from.to_owned();
    while day.as_str() <= to {
        if !office.free(p, &day) {
            *out.entry(day[..4].to_owned()).or_default() += if half { 1 } else { 2 };
        }
        day = shift_day(&day, 1);
    }
    Ok(out)
}

/// One day of one person in the roster.
#[derive(Debug, Clone, Serialize)]
pub struct Cell {
    /// The shift that counts.
    pub shift_id: Option<String>,
    pub shift: String,
    pub off: bool,
    /// Differs from the usual week.
    pub own: bool,
    /// A holiday, a closed day or leave.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RosterRow {
    pub id: String,
    pub name: String,
    pub role: &'static str,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Roster {
    pub days: Vec<String>,
    pub shifts: Vec<ShiftInfo>,
    pub people: Vec<RosterRow>,
}

/// Staff › Roster: seven days from this one.
pub async fn roster(db: &Db, scope: &Scope, from: &str, now: i64) -> Result<Roster> {
    if day_ms(from) == 0 {
        return bad("Pick a week");
    }
    let office = Office::load(db, None).await?;
    let days: Vec<String> = (0..7).map(|n| shift_day(from, n)).collect();
    let cell = |p: &Person, day: &String| {
        let id = p.roster.get(day).cloned().unwrap_or_else(|| p.assigned(day).and_then(|a| a.shift_id.clone()));
        let off = p.off(day);
        let id = id.filter(|i| !off && office.shifts.contains_key(i));
        let leave = p.away(day).map(|l| {
            let name = l.name.clone().unwrap_or_else(|| "Leave".into());
            if l.is_half == 1 { format!("{name}, half a day") } else { name }
        });
        Cell {
            shift: id.as_ref().and_then(|i| office.shifts.get(i)).map(|s| s.0.clone()).unwrap_or_default(),
            shift_id: id,
            off,
            own: p.roster.contains_key(day),
            note: leave.or_else(|| office.holiday(p, day).or_else(|| office.closed_on(p, day)).map(Into::into)),
        }
    };
    let people = office
        .people
        .iter()
        .filter(|p| p.active && p.clinics.iter().any(|c| scope.clinic(c)))
        .map(|p| RosterRow { id: p.id.clone(), name: p.name.clone(), role: p.role(), cells: days.iter().map(|d| cell(p, d)).collect() })
        .collect();
    Ok(Roster { days, shifts: shift_board(db, scope, now).await?.shifts, people })
}

/// Is this person one of the manager's?
pub(super) async fn check_person(db: &Db, scope: &Scope, user_id: &str) -> Result<String> {
    let office = Office::load(db, Some(user_id)).await?;
    office.person(user_id)?.clinics.iter().find(|c| scope.clinic(c)).cloned().ok_or(StoreError::NotFound)
}

/// One line of what is known about a day.
#[derive(Debug, Clone, Serialize)]
pub struct Trail {
    pub at: i64,
    pub what: String,
    pub more: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DayPage {
    pub user_id: String,
    pub name: String,
    pub shift: String,
    pub info: DayInfo,
    /// When the shift ended for each session, in their order.
    pub shift_ends: Vec<Option<i64>>,
    pub trail: Vec<Trail>,
}

fn how_long(min: i64) -> String {
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// All that is known about a person's day. `scope` None: they look at their own.
pub async fn day_page(db: &Db, scope: Option<&Scope>, user_id: &str, day: &str, now: i64) -> Result<DayPage> {
    if day_ms(day) == 0 {
        return bad("Pick a day");
    }
    let office = Office::load(db, Some(user_id)).await?;
    let p = office.person(user_id)?;
    if scope.is_some_and(|s| !p.clinics.iter().any(|c| s.clinic(c))) {
        return Err(StoreError::NotFound);
    }
    let books = books(db, Some(user_id), &shift_day(day, -1), &shift_day(day, 1)).await?;
    let book = books.get(user_id);
    let stays: Vec<Stay> = book.map(Book::stays).unwrap_or_default().into_iter().filter(|s| s.row.day == day).collect();
    let mut trail: Vec<Trail> = vec![];
    for r in book.map(|b| b.rows.as_slice()).unwrap_or_default().iter().filter(|r| r.day == day) {
        let inside = r.distance_m.map(|d| format!("{d} m from the clinic, inside"));
        let by = r.by_name.clone().unwrap_or_else(|| "a manager".into());
        let written = r.at.map(clock);
        let (at, what, mut more) = match (r.kind.as_str(), r.source.as_str()) {
            ("in", "manager") => (r.at.unwrap_or(r.made_at), format!("Check in written by {by}"), vec![]),
            ("in", "screen") => (r.at.unwrap_or(r.made_at), "Checked in at the attendance screen".into(), vec![]),
            ("out", "screen") => (r.at.unwrap_or(r.made_at), "Checked out at the attendance screen".into(), vec![]),
            ("in", _) => (r.at.unwrap_or(r.made_at), "Checked in".into(), vec![]),
            ("out", "system") => {
                let as_what = written.map(|w| format!("Written as {w}, the shift end")).unwrap_or_else(|| "The time is not known".into());
                (r.made_at, "Checked out by the system".into(), vec![as_what])
            }
            ("out", "manager") => {
                let extra = (r.overtime_min > 0).then(|| format!("{} overtime", how_long(r.overtime_min)));
                (r.made_at, format!("{by} wrote: left at {}", written.unwrap_or_default()), extra.into_iter().collect())
            }
            ("stay", _) => (r.made_at, format!("Still working, until {} at most", written.unwrap_or_default()), vec![]),
            ("ask", _) => (r.made_at, "Asked if still at work".into(), vec![]),
            _ => (r.at.unwrap_or(r.made_at), "Checked out".into(), vec![]),
        };
        more.extend(inside);
        if scope.is_some() && r.kind == "in" && r.source == "phone" {
            more.extend(phone_words(db, r).await?);
        }
        more.extend(r.reason.as_ref().map(|t| format!("\"{t}\"")));
        trail.push(Trail { at, what, more: (!more.is_empty()).then(|| more.join(". ")) });
    }
    for a in book.map(|b| b.asked.as_slice()).unwrap_or_default().iter().filter(|a| stays.iter().any(|s| s.s.id == a.punch_id)) {
        trail.push(Trail { at: a.created_at, what: format!("Says they left at {}", clock(a.left_at)), more: Some(format!("\"{}\"", a.reason)) });
    }
    let refused: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        &db.sql("SELECT at, why, distance_m, accuracy_m FROM attendance_refusals WHERE user_id = ? AND day = ? AND deleted_at IS NULL ORDER BY at LIMIT 50"),
    )
    .bind(user_id)
    .bind(day)
    .fetch_all(db.pool())
    .await?;
    for (at, why, distance, accuracy) in refused {
        let more = if why == "weak" { format!("The phone was only sure to within {accuracy} m") } else { format!("{distance} m from the clinic, outside") };
        trail.push(Trail { at, what: "Tried, and was refused".into(), more: Some(more) });
    }
    trail.sort_by_key(|t| t.at);
    let s = stays.first().map(|s| s.row.shift()).unwrap_or_else(|| office.shift(p, day));
    let shift = if s.parts.is_empty() { "No shift".into() } else { format!("{} shift, {}", s.name, times(&s.parts)) };
    let shift_ends = stays.iter().map(|s| s.row.shift_end()).collect();
    Ok(DayPage { user_id: p.id.clone(), name: p.name.clone(), shift, info: day_info(&office, p, book, day, now), shift_ends, trail })
}

/// Whose phone it seems to be: shown to the manager, never a reason to refuse.
async fn phone_words(db: &Db, r: &Row) -> Result<Option<String>> {
    let Some(device) = r.device.as_deref() else { return Ok(None) };
    let other: Option<String> = sqlx::query_scalar(&db.sql(
        "SELECT u.name FROM attendance_punches p JOIN users u ON u.id = p.user_id WHERE p.device = ? AND p.user_id <> ? AND p.made_at > ? AND p.deleted_at IS NULL LIMIT 1",
    ))
    .bind(device)
    .bind(&r.user_id)
    .bind(r.made_at - 30 * 24 * HOUR)
    .fetch_optional(db.pool())
    .await?;
    if let Some(name) = other {
        return Ok(Some(format!("{name} used this phone too")));
    }
    let (before, same): (i64, i64) = sqlx::query_as(&db.sql(
        "SELECT CAST(COUNT(*) AS BIGINT), CAST(COALESCE(SUM(CASE WHEN device = ? THEN 1 ELSE 0 END), 0) AS BIGINT) FROM attendance_punches \
         WHERE user_id = ? AND kind = 'in' AND source = 'phone' AND made_at < ? AND deleted_at IS NULL",
    ))
    .bind(device)
    .bind(&r.user_id)
    .bind(r.made_at)
    .fetch_one(db.pool())
    .await?;
    Ok(Some(
        if same > 0 {
            "Their usual phone"
        } else if before == 0 {
            "Their first time"
        } else {
            "A phone they have not used before"
        }
        .into(),
    ))
}

/// The manager who writes: nobody but a company admin decides about their own time.
pub(super) fn may_decide(scope: &Scope, by: &str, user_id: &str, clinic_id: &str) -> Result<()> {
    if !scope.clinic(clinic_id) {
        return Err(StoreError::NotFound);
    }
    if by == user_id && !scope.company_admin {
        return bad("Someone else has to approve your own time");
    }
    Ok(())
}

pub(super) fn note_of(note: &str) -> Result<Option<&str>> {
    let n = note.trim();
    if n.chars().count() > 300 { bad("Keep the note under 300 letters") } else { Ok(Some(n).filter(|n| !n.is_empty())) }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Decision {
    /// "18:20"
    pub left_at: String,
    /// Count the time after the shift as overtime.
    pub overtime: bool,
    pub note: String,
}

/// Approve or change when someone left. The lines before stay as they were.
pub async fn decide(db: &Db, scope: &Scope, by: &str, session: &str, d: &Decision, now: i64) -> Result<()> {
    let user: String = sqlx::query_scalar(&db.sql("SELECT user_id FROM attendance_punches WHERE id = ? AND kind = 'in' AND deleted_at IS NULL"))
        .bind(session)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    let note = note_of(&d.note)?;
    let mut tx = db.begin().await?;
    hold(&mut tx, &user).await?;
    let rows = paired(&mut tx, session).await?;
    let row = rows.iter().find(|r| r.id == session).ok_or(StoreError::NotFound)?;
    may_decide(scope, by, &user, &row.clinic_id)?;
    check_open(&mut tx, &row.day).await?;
    let start = row.at.unwrap_or(row.made_at);
    let left = left_time(&row.day, &d.left_at, start, now)?;
    let punches: Vec<Punch> = rows.iter().filter_map(Row::punch).collect();
    let before = rules::sessions(&punches).first().and_then(|s| s.end);
    // To the minute: what was pressed at 17:03:20 is shown, and sent back, as 17:03.
    if before.is_some_and(|b| clock(b) != clock(left)) && note.is_none() {
        return bad("Write a note: the time changes");
    }
    if let Some(next) = next_start(&mut tx, &user, start).await?.filter(|n| left > *n) {
        return bad(format!("They checked in again at {}. Choose a time before that.", clock(next)));
    }
    let left = before.filter(|b| clock(*b) == clock(left) && b.abs_diff(left) < MINUTE as u64).unwrap_or(left);
    let overtime_min = if d.overtime { ((left - row.shift_end().unwrap_or(left)) / MINUTE).max(0) } else { 0 };
    let line = Line { user: &user, clinic: &row.clinic_id, day: &row.day, kind: "out", at: Some(left), made_at: now, source: "manager", ..Line::default() };
    write(&mut tx, Line { pairs_with: Some(session), overtime_min, reason: note, by: Some(by), ..line }).await?;
    settle(&mut tx, session, by, now).await?;
    let day = short_day(&row.day);
    tx.log("attendance", &user, "update", &json!({"day": row.day, "left": clock(left), "overtime_min": overtime_min, "note": note})).await?;
    if by != user {
        let extra = if overtime_min > 0 { format!(", with {} overtime", how_long(overtime_min)) } else { String::new() };
        tell(&mut tx, &user, &row.clinic_id, "attendance.decided", "Your attendance was checked", format!("{day}: left at {}{extra}", clock(left))).await?;
    }
    tx.commit().await
}

/// When they next checked in after this start.
async fn next_start(tx: &mut Tx, user: &str, start: i64) -> Result<Option<i64>> {
    let q = tx.sql("SELECT MIN(at) FROM attendance_punches WHERE user_id = ? AND kind = 'in' AND at > ? AND deleted_at IS NULL");
    Ok(sqlx::query_scalar(&q).bind(user).bind(start).fetch_one(&mut *tx.tx).await?)
}

/// What the person asked for is answered.
async fn settle(tx: &mut Tx, session: &str, by: &str, now: i64) -> Result<()> {
    let ids: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM attendance_requests WHERE punch_id = ? AND status = 'open' AND deleted_at IS NULL"))
        .bind(session)
        .fetch_all(&mut *tx.tx)
        .await?;
    for id in ids {
        let (hlc, dev) = (tx.hlc(), tx.device());
        let q =
            tx.sql("UPDATE attendance_requests SET status = 'done', decided_by = ?, decided_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
        sqlx::query(&q).bind(by).bind(now).bind(hlc).bind(dev).bind(&id).execute(&mut *tx.tx).await?;
        tx.log("attendance_requests", &id, "update", &json!({"status": "done"})).await?;
    }
    Ok(())
}

pub(super) async fn tell(tx: &mut Tx, user: &str, clinic: &str, kind: &str, title: &str, body: String) -> Result<()> {
    let n = New { to: To::User(user), clinic_id: Some(clinic), kind, title: title.into(), body, action_url: Some("/attendance".into()), urgent: false };
    notifications::notify(tx, n).await
}

/// "Check out now", with a reason.
pub async fn check_out_now(db: &Db, scope: &Scope, by: &str, session: &str, reason: &str, now: i64) -> Result<()> {
    let Some(reason) = note_of(reason)? else { return bad("Say why you check them out") };
    let user: String = sqlx::query_scalar(&db.sql("SELECT user_id FROM attendance_punches WHERE id = ? AND kind = 'in' AND deleted_at IS NULL"))
        .bind(session)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    hold(&mut tx, &user).await?;
    let open = open_rows(&mut tx, Some(&user)).await?.into_iter().find(|r| r.id == session);
    let row = open.ok_or_else(|| StoreError::Conflict("They have already checked out".into()))?;
    may_decide(scope, by, &user, &row.clinic_id)?;
    check_open(&mut tx, &row.day).await?;
    let line = Line { user: &user, clinic: &row.clinic_id, day: &row.day, kind: "out", at: Some(now), made_at: now, source: "manager", ..Line::default() };
    write(&mut tx, Line { pairs_with: Some(session), reason: Some(reason), by: Some(by), ..line }).await?;
    settle(&mut tx, session, by, now).await?;
    tx.log("attendance", &user, "update", &json!({"day": row.day, "left": clock(now), "note": reason})).await?;
    if by != user {
        tell(&mut tx, &user, &row.clinic_id, "attendance.decided", "You were checked out", format!("At {}: {reason}", clock(now))).await?;
    }
    tx.commit().await
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AddTime {
    pub user_id: String,
    pub day: String,
    pub came: String,
    /// Empty: still at work (today only).
    pub left: String,
    pub note: String,
}

/// Someone who worked but did not check in: written by the manager.
pub async fn add_time(db: &Db, scope: &Scope, by: &str, t: &AddTime, now: i64) -> Result<()> {
    let office = Office::load(db, Some(&t.user_id)).await?;
    let p = office.person(&t.user_id)?;
    let clinic = p.clinics.iter().find(|c| scope.clinic(c)).ok_or(StoreError::NotFound)?;
    may_decide(scope, by, &p.id, clinic)?;
    let Some(note) = note_of(&t.note)? else { return bad("Write a note: why there was no check in") };
    let today = day_of(now);
    if t.day < shift_day(&today, -LOOK_BACK_DAYS) || t.day > today {
        return bad("Pick today or a day in the last two months");
    }
    let came = time_on(&t.day, &t.came, None)?;
    if came > now {
        return bad("The time they came is still to come");
    }
    let left = match t.left.trim() {
        "" if t.day == today => None,
        "" => return bad("Give the time they left"),
        l => Some(left_time(&t.day, l, came, now)?),
    };
    let mut tx = db.begin().await?;
    hold(&mut tx, &p.id).await?;
    check_open(&mut tx, &t.day).await?;
    let q = tx.sql(&format!("{ROW} AND p.user_id = ? AND p.day >= ? AND p.day <= ? ORDER BY p.made_at"));
    let rows: Vec<Row> = sqlx::query_as(&q).bind(&p.id).bind(shift_day(&t.day, -1)).bind(shift_day(&t.day, 1)).fetch_all(&mut *tx.tx).await?;
    let punches: Vec<Punch> = rows.iter().filter_map(Row::punch).collect();
    let until = left.unwrap_or(now);
    if let Some(s) = rules::sessions(&punches).iter().find(|s| s.start < until && s.end.unwrap_or(if s.closed { s.start } else { now }) > came) {
        return Err(StoreError::Conflict(format!("They were already checked in at {}. Correct that instead.", clock(s.start))));
    }
    if left.is_none() && !open_rows(&mut tx, Some(&p.id)).await?.is_empty() {
        return Err(StoreError::Conflict("They are already checked in".into()));
    }
    let shift = office.shift(p, &t.day);
    let line = |kind, at| Line { user: &p.id, clinic, day: &t.day, kind, at: Some(at), made_at: now, source: "manager", by: Some(by), ..Line::default() };
    let id = write(&mut tx, Line { shift: Some(&shift), reason: Some(note), ..line("in", came) }).await?;
    if let Some(l) = left {
        write(&mut tx, Line { pairs_with: Some(&id), ..line("out", l) }).await?;
    }
    let words = format!("{}: {} to {}", short_day(&t.day), clock(came), left.map(clock).unwrap_or_else(|| "now".into()));
    tx.log("attendance", &p.id, "insert", &json!({"day": t.day, "came": clock(came), "left": left.map(clock), "note": note})).await?;
    if by != p.id {
        tell(&mut tx, &p.id, clinic, "attendance.decided", "Your attendance was written", words).await?;
    }
    tx.commit().await
}

// ---------------------------------------------------------------- forgotten check-outs

/// Ask "Still at work?", close what nobody closed, and blank old points. Doing it twice changes nothing.
pub async fn sweep(db: &Db, now: i64) -> Result<usize> {
    let mut tx = db.begin().await?;
    let open = open_rows(&mut tx, None).await?;
    tx.rollback().await?;
    let r = rules(db).await?;
    let mut done = 0;
    for o in open {
        let mut tx = db.begin().await?;
        hold(&mut tx, &o.user_id).await?;
        let rows = paired(&mut tx, &o.id).await?;
        if rows.iter().any(|x| x.kind == "out") {
            tx.rollback().await?;
            continue;
        }
        let start = o.at.unwrap_or(o.made_at);
        let stay = rows.iter().filter(|x| x.kind == "stay").filter_map(|x| x.at).max();
        let limit = rules::limit(&r, start, o.shift_end(), stay);
        let line = Line { user: &o.user_id, clinic: &o.clinic_id, day: &o.day, made_at: now, source: "system", pairs_with: Some(&o.id), ..Line::default() };
        if now >= limit.close_at {
            write(&mut tx, Line { kind: "out", at: limit.written, ..line }).await?;
            let body = match limit.written {
                Some(w) => format!(
                    "You did not check out on {}. It was written as {}, your shift end. Tell your manager if you left later.",
                    short_day(&o.day),
                    clock(w)
                ),
                None => format!("You did not check out on {}. Tell your manager when you left.", short_day(&o.day)),
            };
            tell(&mut tx, &o.user_id, &o.clinic_id, "attendance.closed", "You were checked out", body).await?;
        } else if now >= limit.ask_at && rows.iter().filter(|x| x.kind == "ask").all(|x| x.made_at < limit.ask_at) {
            write(&mut tx, Line { kind: "ask", ..line }).await?;
            let body = format!("If you do nothing, you are checked out at {}.", clock(limit.close_at));
            tell(&mut tx, &o.user_id, &o.clinic_id, "attendance.ask", "Still at work?", body).await?;
        } else {
            tx.rollback().await?;
            continue;
        }
        tx.commit().await?;
        done += 1;
    }
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql(
        "UPDATE attendance_punches SET lat_e7 = NULL, lng_e7 = NULL, version = version + 1, updated_at = ?, updated_by_device = ? WHERE lat_e7 IS NOT NULL AND made_at < ?",
    );
    sqlx::query(&q).bind(hlc).bind(dev).bind(now - KEEP_POINTS_DAYS * 24 * HOUR).execute(&mut *tx.tx).await?;
    tx.commit().await?;
    Ok(done)
}
