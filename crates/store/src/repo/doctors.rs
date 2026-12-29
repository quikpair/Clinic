//! Settings › Doctors (mock-up docs/mockups/patients-doctors.html): doctors, where they consult and their fees,
//! weekly hours (time slots or token sessions), time off, and doctors' own time-off requests.
//! Tables follow today's ClinicFlow: practitioners, practitioner_clinics, practitioner_schedules,
//! schedule_exceptions, time_off_requests. Times are clinic time: dates `YYYY-MM-DD`, times `HH:MM`.

use super::admin::Scope;
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use serde::{Deserialize, Serialize};
use serde_json::json;

fn stamp(tx: &Tx) -> (i64, String) {
    (tx.hlc(), tx.device())
}

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// `HH:MM`, 24-hour.
pub fn valid_time(t: &str) -> bool {
    let Some((h, m)) = t.split_once(':') else { return false };
    h.len() == 2 && m.len() == 2 && h.parse::<u8>().is_ok_and(|h| h < 24) && m.parse::<u8>().is_ok_and(|m| m < 60)
}

pub fn valid_date(d: &str) -> bool {
    d.len() == 10 && super::patients::age_on("1900-01-01", d).is_some() && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-'
}

/// Token sessions starting before noon give M1, M2…; later ones E1, E2… (today's rule).
pub fn token_letter(start: &str) -> char {
    if start < "12:00" { 'M' } else { 'E' }
}

// ---------------------------------------------------------------- doctors

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct DoctorClinic {
    pub id: String,
    pub clinic_id: String,
    pub clinic_name: String,
    pub department_id: Option<String>,
    pub department_name: Option<String>,
    pub token_prefix: Option<String>,
    pub consultation_fee: Option<i64>,
    pub follow_up_fee: Option<i64>,
    pub follow_up_days: Option<i64>,
    pub is_bookable_online: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Doctor {
    pub id: String,
    pub title: Option<String>,
    pub name: String,
    pub qualification: Option<String>,
    pub speciality: Option<String>,
    pub registration_no: Option<String>,
    pub registration_council: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub user_id: Option<String>,
    pub status: String,
    pub clinics: Vec<DoctorClinic>,
}

#[derive(sqlx::FromRow)]
struct DoctorRow {
    id: String,
    title: Option<String>,
    name: String,
    qualification: Option<String>,
    speciality: Option<String>,
    registration_no: Option<String>,
    registration_council: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    user_id: Option<String>,
    status: String,
}

async fn clinics_of(db: &Db, id: &str) -> Result<Vec<DoctorClinic>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT pc.id, pc.clinic_id, c.name AS clinic_name, pc.department_id, d.name AS department_name, pc.token_prefix, pc.consultation_fee, pc.follow_up_fee, \
         pc.follow_up_days, pc.is_bookable_online FROM practitioner_clinics pc JOIN clinics c ON c.id = pc.clinic_id LEFT JOIN departments d ON d.id = pc.department_id \
         WHERE pc.practitioner_id = ? AND pc.is_active = 1 AND pc.deleted_at IS NULL ORDER BY c.name",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?)
}

const DOC_COLS: &str = "id, title, name, qualification, speciality, registration_no, registration_council, phone, email, user_id, status";

async fn with_clinics(db: &Db, r: DoctorRow) -> Result<Doctor> {
    let clinics = clinics_of(db, &r.id).await?;
    Ok(Doctor {
        id: r.id,
        title: r.title,
        name: r.name,
        qualification: r.qualification,
        speciality: r.speciality,
        registration_no: r.registration_no,
        registration_council: r.registration_council,
        phone: r.phone,
        email: r.email,
        user_id: r.user_id,
        status: r.status,
        clinics,
    })
}

/// A clinic admin sees doctors at their clinics (and new ones not set up at any clinic yet).
fn visible(scope: &Scope, d: &Doctor) -> bool {
    scope.all || d.clinics.is_empty() || d.clinics.iter().any(|c| scope.clinic(&c.clinic_id))
}

pub async fn doctors(db: &Db, scope: &Scope) -> Result<Vec<Doctor>> {
    let rows: Vec<DoctorRow> =
        sqlx::query_as(&format!("SELECT {DOC_COLS} FROM practitioners WHERE deleted_at IS NULL ORDER BY name")).fetch_all(db.pool()).await?;
    let mut out = Vec::new();
    for r in rows {
        let d = with_clinics(db, r).await?;
        if visible(scope, &d) {
            out.push(d);
        }
    }
    Ok(out)
}

pub async fn doctor(db: &Db, scope: &Scope, id: &str) -> Result<Doctor> {
    let r: DoctorRow = sqlx::query_as(&db.sql(&format!("SELECT {DOC_COLS} FROM practitioners WHERE id = ? AND deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    let d = with_clinics(db, r).await?;
    if visible(scope, &d) { Ok(d) } else { Err(StoreError::NotFound) }
}

/// The doctor linked to a staff login (for "My time off").
pub async fn doctor_of_user(db: &Db, user_id: &str) -> Result<Option<Doctor>> {
    let r: Option<DoctorRow> = sqlx::query_as(&db.sql(&format!("SELECT {DOC_COLS} FROM practitioners WHERE user_id = ? AND deleted_at IS NULL")))
        .bind(user_id)
        .fetch_optional(db.pool())
        .await?;
    match r {
        Some(r) => Ok(Some(with_clinics(db, r).await?)),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DoctorInput {
    #[serde(default)]
    pub title: Option<String>,
    pub name: String,
    #[serde(default)]
    pub qualification: Option<String>,
    #[serde(default)]
    pub speciality: Option<String>,
    #[serde(default)]
    pub registration_no: Option<String>,
    #[serde(default)]
    pub registration_council: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// The doctor's own staff login (optional).
    #[serde(default)]
    pub user_id: Option<String>,
    /// active | inactive
    #[serde(default)]
    pub status: Option<String>,
}

fn details(d: &DoctorInput) -> [Option<String>; 7] {
    [&d.title, &d.qualification, &d.speciality, &d.registration_no, &d.registration_council, &d.phone, &d.email].map(clean)
}

pub(crate) async fn add_doctor_in(tx: &mut Tx, d: &DoctorInput, user: Option<&str>, status: &str) -> Result<String> {
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(tx);
    let name = d.name.trim();
    let sql = tx.sql(
        "INSERT INTO practitioners (title, qualification, speciality, registration_no, registration_council, phone, email, id, name, user_id, status, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    );
    let mut q = sqlx::query(&sql);
    for v in details(d) {
        q = q.bind(v);
    }
    q.bind(&id).bind(name).bind(user).bind(status).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    tx.log("practitioners", &id, "insert", &json!({"name": name})).await?;
    Ok(id)
}

pub async fn save_doctor(db: &Db, scope: &Scope, id: Option<&str>, d: &DoctorInput) -> Result<Doctor> {
    let name = d.name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("Fill in the doctor's name".into()));
    }
    let user = clean(&d.user_id);
    if let Some(u) = &user {
        let exists: i64 = sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM users WHERE id = ? AND deleted_at IS NULL")).bind(u).fetch_one(db.pool()).await?;
        if exists == 0 {
            return Err(StoreError::Invalid("Unknown staff login".into()));
        }
        let taken: Option<String> = sqlx::query_scalar(&db.sql("SELECT name FROM practitioners WHERE user_id = ? AND deleted_at IS NULL AND id <> ?"))
            .bind(u)
            .bind(id.unwrap_or(""))
            .fetch_optional(db.pool())
            .await?;
        if let Some(other) = taken {
            return Err(StoreError::Conflict(format!("That login is already linked to {other}")));
        }
    }
    let status = if d.status.as_deref() == Some("inactive") { "inactive" } else { "active" };
    let vals = details(d);
    let mut tx = db.begin().await?;
    let id = match id {
        Some(id) => {
            doctor(db, scope, id).await?;
            let (hlc, dev) = stamp(&tx);
            let sql = tx.sql(
                "UPDATE practitioners SET title = ?, qualification = ?, speciality = ?, registration_no = ?, registration_council = ?, phone = ?, email = ?, name = ?, user_id = ?, status = ?, \
                 version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
            );
            let mut q = sqlx::query(&sql);
            for v in &vals {
                q = q.bind(v.clone());
            }
            q.bind(name).bind(&user).bind(status).bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await?;
            tx.log("practitioners", id, "update", &json!({"name": name})).await?;
            id.to_owned()
        }
        None => add_doctor_in(&mut tx, d, user.as_deref(), status).await?,
    };
    tx.commit().await?;
    doctor(db, &Scope { all: true, ..Default::default() }, &id).await
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ClinicFee {
    pub clinic_id: String,
    #[serde(default)]
    pub department_id: Option<String>,
    /// Paise.
    #[serde(default)]
    pub consultation_fee: Option<i64>,
    #[serde(default)]
    pub follow_up_fee: Option<i64>,
    #[serde(default)]
    pub follow_up_days: Option<i64>,
    #[serde(default)]
    pub is_bookable_online: bool,
    /// Letters before token numbers at this clinic, e.g. AM → AM-01.
    #[serde(default)]
    pub token_prefix: Option<String>,
}

/// The doctor's place in a clinic, already checked.
pub(crate) async fn put_clinic(tx: &mut Tx, doctor_id: &str, f: &ClinicFee, dept: Option<&str>, prefix: Option<&str>) -> Result<()> {
    let (hlc, dev) = stamp(tx);
    let id = clinicflow_domain::new_id();
    let q = tx.sql(
        "INSERT INTO practitioner_clinics (id, practitioner_id, clinic_id, department_id, token_prefix, consultation_fee, follow_up_fee, follow_up_days, is_bookable_online, booking_window_days, is_active, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 30, 1, 1, ?, ?) \
         ON CONFLICT (practitioner_id, clinic_id) DO UPDATE SET department_id = excluded.department_id, token_prefix = excluded.token_prefix, consultation_fee = excluded.consultation_fee, \
         follow_up_fee = excluded.follow_up_fee, follow_up_days = excluded.follow_up_days, is_bookable_online = excluded.is_bookable_online, is_active = 1, deleted_at = NULL, \
         version = practitioner_clinics.version + 1, updated_at = excluded.updated_at, updated_by_device = excluded.updated_by_device",
    );
    sqlx::query(&q)
        .bind(&id)
        .bind(doctor_id)
        .bind(&f.clinic_id)
        .bind(dept)
        .bind(prefix)
        .bind(f.consultation_fee)
        .bind(f.follow_up_fee)
        .bind(f.follow_up_days)
        .bind(super::flag(f.is_bookable_online))
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("practitioner_clinics", &format!("{doctor_id}:{}", f.clinic_id), "upsert", &json!({"consultation_fee": f.consultation_fee})).await?;
    Ok(())
}

/// Add the doctor at a clinic, or change their department and fees there.
pub async fn save_clinic_fee(db: &Db, scope: &Scope, doctor_id: &str, f: &ClinicFee) -> Result<Doctor> {
    doctor(db, scope, doctor_id).await?;
    if !scope.clinic(&f.clinic_id) {
        return Err(StoreError::Invalid("You can only change your own clinics".into()));
    }
    super::admin::clinic(db, &f.clinic_id).await?;
    let dept = clean(&f.department_id);
    if let Some(d) = &dept
        && !super::admin::departments(db, &f.clinic_id).await?.iter().any(|x| &x.id == d)
    {
        return Err(StoreError::Invalid("That department is not in this clinic".into()));
    }
    for v in [f.consultation_fee, f.follow_up_fee].into_iter().flatten() {
        if !(0..=10_000_000).contains(&v) {
            return Err(StoreError::Invalid("Fees: between ₹0 and ₹1,00,000".into()));
        }
    }
    if f.follow_up_days.is_some_and(|d| !(0..=365).contains(&d)) {
        return Err(StoreError::Invalid("Follow-up within: 0 to 365 days".into()));
    }
    let prefix = clean(&f.token_prefix).map(|p| p.to_uppercase());
    if prefix.as_deref().is_some_and(|p| p.len() > 4 || !p.chars().all(|c| c.is_ascii_alphanumeric())) {
        return Err(StoreError::Invalid("Token letters: up to 4 letters or digits".into()));
    }
    let mut tx = db.begin().await?;
    put_clinic(&mut tx, doctor_id, f, dept.as_deref(), prefix.as_deref()).await?;
    tx.commit().await?;
    doctor(db, scope, doctor_id).await
}

/// The doctor no longer consults at this clinic (their hours there stop too). History stays.
pub async fn remove_clinic(db: &Db, scope: &Scope, doctor_id: &str, clinic_id: &str) -> Result<Doctor> {
    doctor(db, scope, doctor_id).await?;
    if !scope.clinic(clinic_id) {
        return Err(StoreError::Invalid("You can only change your own clinics".into()));
    }
    let mut tx = db.begin().await?;
    for t in ["practitioner_clinics", "practitioner_schedules"] {
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql(&format!(
            "UPDATE {t} SET is_active = 0, version = version + 1, updated_at = ?, updated_by_device = ? WHERE practitioner_id = ? AND clinic_id = ? AND deleted_at IS NULL"
        )))
        .bind(hlc)
        .bind(dev)
        .bind(doctor_id)
        .bind(clinic_id)
        .execute(&mut *tx.tx)
        .await?;
        tx.log(t, &format!("{doctor_id}:{clinic_id}"), "update", &json!({"is_active": false})).await?;
    }
    tx.commit().await?;
    doctor(db, scope, doctor_id).await
}

// ---------------------------------------------------------------- hours

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Session {
    /// 1 = Monday … 7 = Sunday.
    pub weekday: i64,
    pub start_time: String,
    pub end_time: String,
    /// slot | token
    pub booking_mode: String,
    /// Time slots: minutes per slot. Token sessions: minutes per patient (for the waiting time shown).
    pub slot_minutes: i64,
    /// Token sessions: most tokens (none: no limit).
    #[serde(default)]
    pub max_bookings: Option<i64>,
}

pub async fn hours(db: &Db, doctor_id: &str, clinic_id: &str) -> Result<Vec<Session>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT weekday, start_time, end_time, booking_mode, slot_minutes, max_bookings FROM practitioner_schedules \
         WHERE practitioner_id = ? AND clinic_id = ? AND is_active = 1 AND deleted_at IS NULL ORDER BY weekday, start_time",
    ))
    .bind(doctor_id)
    .bind(clinic_id)
    .fetch_all(db.pool())
    .await?)
}

pub(crate) const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// Check a week of sessions: real times, from before to, nothing overlapping on a day.
pub fn check_week(sessions: &[Session]) -> Result<()> {
    for s in sessions {
        let day = DAYS.get((s.weekday - 1) as usize).ok_or_else(|| StoreError::Invalid("Unknown day".into()))?;
        if !valid_time(&s.start_time) || !valid_time(&s.end_time) || s.start_time >= s.end_time {
            return Err(StoreError::Invalid(format!("{day}: a session needs From before To")));
        }
        if s.booking_mode != "slot" && s.booking_mode != "token" {
            return Err(StoreError::Invalid("Booking: time slots or token".into()));
        }
        if !(1..=240).contains(&s.slot_minutes) {
            return Err(StoreError::Invalid(format!("{day}: minutes per patient between 1 and 240")));
        }
        if s.max_bookings.is_some_and(|m| !(1..=999).contains(&m)) {
            return Err(StoreError::Invalid(format!("{day}: max tokens between 1 and 999")));
        }
    }
    for (i, a) in sessions.iter().enumerate() {
        for b in &sessions[i + 1..] {
            if a.weekday == b.weekday && a.start_time < b.end_time && b.start_time < a.end_time {
                return Err(StoreError::Invalid(format!("{}: two sessions overlap", DAYS[(a.weekday - 1) as usize])));
            }
        }
    }
    Ok(())
}

pub(crate) async fn add_session(tx: &mut Tx, doctor_id: &str, clinic_id: &str, s: &Session) -> Result<()> {
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(tx);
    sqlx::query(&tx.sql(
            "INSERT INTO practitioner_schedules (id, practitioner_id, clinic_id, weekday, start_time, end_time, slot_minutes, capacity_per_slot, max_bookings, booking_mode, is_active, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?, 1, 1, ?, ?)",
        ))
        .bind(&id)
        .bind(doctor_id)
        .bind(clinic_id)
        .bind(s.weekday)
        .bind(&s.start_time)
        .bind(&s.end_time)
        .bind(s.slot_minutes)
        .bind(s.max_bookings)
        .bind(&s.booking_mode)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    Ok(())
}

/// Replace the doctor's weekly hours at one clinic. Hours never overlap the doctor's hours at another clinic.
pub async fn save_hours(db: &Db, scope: &Scope, doctor_id: &str, clinic_id: &str, sessions: &[Session]) -> Result<Vec<Session>> {
    let d = doctor(db, scope, doctor_id).await?;
    if !scope.clinic(clinic_id) {
        return Err(StoreError::Invalid("You can only change your own clinics".into()));
    }
    if !d.clinics.iter().any(|c| c.clinic_id == clinic_id) {
        return Err(StoreError::Invalid("Add the doctor at this clinic first (Clinics & fees)".into()));
    }
    let mut sessions = sessions.to_vec();
    for s in &mut sessions {
        if s.booking_mode == "slot" {
            s.max_bookings = None;
        }
    }
    check_week(&sessions)?;
    for other in d.clinics.iter().filter(|c| c.clinic_id != clinic_id) {
        for o in hours(db, doctor_id, &other.clinic_id).await? {
            if let Some(s) = sessions.iter().find(|s| s.weekday == o.weekday && s.start_time < o.end_time && o.start_time < s.end_time) {
                return Err(StoreError::Conflict(format!(
                    "{} {}–{} clashes with {} hours at {}",
                    DAYS[(s.weekday - 1) as usize],
                    s.start_time,
                    s.end_time,
                    d.name,
                    other.clinic_name
                )));
            }
        }
    }
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "UPDATE practitioner_schedules SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE practitioner_id = ? AND clinic_id = ? AND deleted_at IS NULL",
    ))
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .bind(doctor_id)
    .bind(clinic_id)
    .execute(&mut *tx.tx)
    .await?;
    for s in &sessions {
        add_session(&mut tx, doctor_id, clinic_id, s).await?;
    }
    tx.log("practitioner_schedules", &format!("{doctor_id}:{clinic_id}"), "replace", &json!({"sessions": sessions.len()})).await?;
    tx.commit().await?;
    hours(db, doctor_id, clinic_id).await
}

// ---------------------------------------------------------------- time off

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TimeOffInput {
    /// leave | blocked | extra
    #[serde(rename = "type")]
    pub kind: String,
    /// None: all clinics.
    #[serde(default)]
    pub clinic_id: Option<String>,
    pub from_date: String,
    #[serde(default)]
    pub to_date: Option<String>,
    /// Blocked time and extra sessions: the hours. Leave is whole days.
    #[serde(default)]
    pub from_time: Option<String>,
    #[serde(default)]
    pub to_time: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// Extra session: minutes per slot.
    #[serde(default)]
    pub slot_minutes: Option<i64>,
}

/// `(starts_at, ends_at)` as `YYYY-MM-DDTHH:MM`.
fn period(t: &TimeOffInput) -> Result<(String, String)> {
    if !matches!(t.kind.as_str(), "leave" | "blocked" | "extra") {
        return Err(StoreError::Invalid("Choose leave, blocked time or an extra session".into()));
    }
    let from = t.from_date.trim();
    let to = clean(&t.to_date).unwrap_or_else(|| from.to_owned());
    if !valid_date(from) || !valid_date(&to) || to.as_str() < from {
        return Err(StoreError::Invalid("Dates: From on or before To".into()));
    }
    if t.kind == "leave" {
        return Ok((format!("{from}T00:00"), format!("{to}T23:59")));
    }
    let (a, b) = (clean(&t.from_time).unwrap_or_default(), clean(&t.to_time).unwrap_or_default());
    if !valid_time(&a) || !valid_time(&b) || (from == to && a >= b) {
        return Err(StoreError::Invalid("Times: From before To".into()));
    }
    if t.kind == "extra" && from != to {
        return Err(StoreError::Invalid("An extra session is on one day".into()));
    }
    Ok((format!("{from}T{a}"), format!("{to}T{b}")))
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TimeOff {
    pub id: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub clinic_id: Option<String>,
    pub clinic_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub reason: Option<String>,
}

/// Time off and extra sessions that have not ended yet.
pub async fn time_off(db: &Db, doctor_id: &str) -> Result<Vec<TimeOff>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT e.id, e.type, e.clinic_id, c.name AS clinic_name, e.starts_at, e.ends_at, e.reason FROM schedule_exceptions e LEFT JOIN clinics c ON c.id = e.clinic_id \
         WHERE e.practitioner_id = ? AND e.ends_at >= ? AND e.deleted_at IS NULL ORDER BY e.starts_at",
    ))
    .bind(doctor_id)
    .bind(format!("{}T00:00", today()))
    .fetch_all(db.pool())
    .await?)
}

pub(super) async fn insert_exception(tx: &mut Tx, doctor_id: &str, t: &TimeOffInput, user: Option<&str>) -> Result<String> {
    let (starts, ends) = period(t)?;
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(tx);
    sqlx::query(&tx.sql(
        "INSERT INTO schedule_exceptions (id, practitioner_id, clinic_id, type, starts_at, ends_at, slot_minutes, reason, created_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(doctor_id)
    .bind(clean(&t.clinic_id))
    .bind(&t.kind)
    .bind(&starts)
    .bind(&ends)
    .bind(if t.kind == "extra" { t.slot_minutes.or(Some(10)) } else { None })
    .bind(clean(&t.reason))
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("schedule_exceptions", &id, "insert", &json!({"practitioner_id": doctor_id, "type": t.kind, "starts_at": starts})).await?;
    Ok(id)
}

fn check_clinic_choice(scope: &Scope, d: &Doctor, clinic: &Option<String>) -> Result<()> {
    match clean(clinic) {
        Some(c) => {
            if !d.clinics.iter().any(|x| x.clinic_id == c) {
                return Err(StoreError::Invalid("The doctor does not consult at that clinic".into()));
            }
            if !scope.clinic(&c) {
                return Err(StoreError::Invalid("You can only change your own clinics".into()));
            }
        }
        None if !scope.all && !d.clinics.iter().all(|x| scope.clinic(&x.clinic_id)) => {
            return Err(StoreError::Invalid("Choose your clinic — the doctor also works at clinics you don't manage".into()));
        }
        None => {}
    }
    Ok(())
}

pub async fn add_time_off(db: &Db, scope: &Scope, doctor_id: &str, t: &TimeOffInput, user: Option<&str>) -> Result<Vec<TimeOff>> {
    let d = doctor(db, scope, doctor_id).await?;
    check_clinic_choice(scope, &d, &t.clinic_id)?;
    if t.kind == "extra" && clean(&t.clinic_id).is_none() {
        return Err(StoreError::Invalid("Choose the clinic for the extra session".into()));
    }
    let mut tx = db.begin().await?;
    insert_exception(&mut tx, doctor_id, t, user).await?;
    tx.commit().await?;
    time_off(db, doctor_id).await
}

pub async fn remove_time_off(db: &Db, scope: &Scope, doctor_id: &str, id: &str) -> Result<Vec<TimeOff>> {
    let d = doctor(db, scope, doctor_id).await?;
    let clinic: Option<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT clinic_id FROM schedule_exceptions WHERE id = ? AND practitioner_id = ? AND deleted_at IS NULL"))
            .bind(id)
            .bind(doctor_id)
            .fetch_optional(db.pool())
            .await?;
    let Some(clinic) = clinic else { return Err(StoreError::NotFound) };
    check_clinic_choice(scope, &d, &clinic)?;
    let mut tx = db.begin().await?;
    drop_exception(&mut tx, id).await?;
    tx.commit().await?;
    time_off(db, doctor_id).await
}

pub(super) async fn drop_exception(tx: &mut Tx, id: &str) -> Result<()> {
    let (hlc, dev) = stamp(tx);
    sqlx::query(&tx.sql("UPDATE schedule_exceptions SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .bind(id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("schedule_exceptions", id, "delete", &json!({})).await
}

// ---------------------------------------------------------------- doctors' requests

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Request {
    pub id: String,
    pub practitioner_id: String,
    pub doctor_name: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub clinic_id: Option<String>,
    pub clinic_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub reason: Option<String>,
    /// pending | approved | rejected | cancelled
    pub status: String,
    pub created_at: i64,
    pub decided_at: Option<i64>,
    pub decided_by_name: Option<String>,
    pub decision_note: Option<String>,
}

const REQ_SELECT: &str = "SELECT r.id, r.practitioner_id, p.name AS doctor_name, r.type, r.clinic_id, c.name AS clinic_name, r.starts_at, r.ends_at, r.reason, r.status, \
    r.created_at, r.decided_at, u.name AS decided_by_name, r.decision_note FROM time_off_requests r JOIN practitioners p ON p.id = r.practitioner_id \
    LEFT JOIN clinics c ON c.id = r.clinic_id LEFT JOIN users u ON u.id = r.decided_by";

pub async fn requests_of(db: &Db, doctor_id: &str) -> Result<Vec<Request>> {
    Ok(sqlx::query_as(&db.sql(&format!("{REQ_SELECT} WHERE r.practitioner_id = ? AND r.deleted_at IS NULL ORDER BY r.created_at DESC LIMIT 50")))
        .bind(doctor_id)
        .fetch_all(db.pool())
        .await?)
}

/// Requests waiting for the desk, for doctors this admin manages.
pub async fn pending(db: &Db, scope: &Scope) -> Result<Vec<Request>> {
    let all: Vec<Request> =
        sqlx::query_as(&format!("{REQ_SELECT} WHERE r.status = 'pending' AND r.deleted_at IS NULL ORDER BY r.starts_at")).fetch_all(db.pool()).await?;
    let mut out = Vec::new();
    for r in all {
        if doctor(db, scope, &r.practitioner_id).await.is_ok() {
            out.push(r);
        }
    }
    Ok(out)
}

/// A doctor asks for time off. Their slots stay open until the desk approves.
pub async fn ask(db: &Db, user_id: &str, t: &TimeOffInput) -> Result<Vec<Request>> {
    let d = doctor_of_user(db, user_id).await?.ok_or_else(|| StoreError::Invalid("Your login is not linked to a doctor".into()))?;
    if t.kind == "extra" {
        return Err(StoreError::Invalid("Ask for leave or blocked time".into()));
    }
    let (starts, ends) = period(t)?;
    if starts.as_str() < today().as_str() {
        return Err(StoreError::Invalid("Time off can't start in the past".into()));
    }
    if let Some(c) = clean(&t.clinic_id)
        && !d.clinics.iter().any(|x| x.clinic_id == c)
    {
        return Err(StoreError::Invalid("You don't consult at that clinic".into()));
    }
    let mut tx = db.begin().await?;
    let id = clinicflow_domain::new_id();
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "INSERT INTO time_off_requests (id, practitioner_id, clinic_id, type, starts_at, ends_at, reason, status, requested_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(&d.id)
    .bind(clean(&t.clinic_id))
    .bind(&t.kind)
    .bind(&starts)
    .bind(&ends)
    .bind(clean(&t.reason))
    .bind(user_id)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("time_off_requests", &id, "insert", &json!({"practitioner_id": d.id})).await?;
    for role in [clinicflow_domain::roles::Role::ClinicAdmin, clinicflow_domain::roles::Role::CompanyAdmin] {
        notifications::notify(
            &mut tx,
            New {
                to: To::Role(role),
                clinic_id: clean(&t.clinic_id).as_deref(),
                kind: "time_off.requested",
                title: format!("{} asks for time off", d.name),
                body: format!("{} {} to {}", if t.kind == "leave" { "Leave" } else { "Blocked" }, &starts[..10], &ends[..10]),
                action_url: Some(format!("/settings/doctors/{}", d.id)),
                urgent: false,
            },
        )
        .await?;
    }
    tx.commit().await?;
    requests_of(db, &d.id).await
}

/// The doctor takes back a request that is still waiting.
pub async fn withdraw(db: &Db, user_id: &str, request_id: &str) -> Result<Vec<Request>> {
    let d = doctor_of_user(db, user_id).await?.ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    let n = sqlx::query(&tx.sql(
        "UPDATE time_off_requests SET status = 'cancelled', version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND practitioner_id = ? AND status = 'pending'",
    ))
    .bind(hlc)
    .bind(dev)
    .bind(request_id)
    .bind(&d.id)
    .execute(&mut *tx.tx)
    .await?;
    if n.rows_affected() == 0 {
        return Err(StoreError::Conflict("This request was already decided".into()));
    }
    tx.log("time_off_requests", request_id, "update", &json!({"status": "cancelled"})).await?;
    tx.commit().await?;
    requests_of(db, &d.id).await
}

/// Approve (the time off is added and the slots go) or decline. The doctor is told.
pub async fn decide(db: &Db, scope: &Scope, request_id: &str, approve: bool, note: Option<&str>, user: &str) -> Result<Request> {
    let r: Request = sqlx::query_as(&db.sql(&format!("{REQ_SELECT} WHERE r.id = ? AND r.deleted_at IS NULL")))
        .bind(request_id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    if r.status != "pending" {
        return Err(StoreError::Conflict("This request was already decided or withdrawn".into()));
    }
    let d = doctor(db, scope, &r.practitioner_id).await?;
    check_clinic_choice(scope, &d, &r.clinic_id)?;
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    let mut tx = db.begin().await?;
    let exception = if approve {
        let t = TimeOffInput {
            kind: r.kind.clone(),
            clinic_id: r.clinic_id.clone(),
            from_date: r.starts_at[..10].to_owned(),
            to_date: Some(r.ends_at[..10].to_owned()),
            from_time: Some(r.starts_at[11..].to_owned()),
            to_time: Some(r.ends_at[11..].to_owned()),
            reason: r.reason.clone(),
            slot_minutes: None,
        };
        Some(insert_exception(&mut tx, &r.practitioner_id, &t, Some(user)).await?)
    } else {
        None
    };
    let status = if approve { "approved" } else { "rejected" };
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql(
        "UPDATE time_off_requests SET status = ?, decided_by = ?, decided_at = ?, decision_note = ?, schedule_exception_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? \
         WHERE id = ? AND status = 'pending'",
    ))
    .bind(status)
    .bind(user)
    .bind(now_ms())
    .bind(note)
    .bind(&exception)
    .bind(hlc)
    .bind(dev)
    .bind(request_id)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("time_off_requests", request_id, "update", &json!({"status": status})).await?;
    if let Some(u) = &d.user_id {
        notifications::notify(
            &mut tx,
            New {
                to: To::User(u),
                clinic_id: r.clinic_id.as_deref(),
                kind: "time_off.decided",
                title: if approve { "Time off approved".into() } else { "Time off declined".into() },
                body: format!("{} to {}{}", &r.starts_at[..10], &r.ends_at[..10], note.map(|n| format!(" — {n}")).unwrap_or_default()),
                action_url: None,
                urgent: false,
            },
        )
        .await?;
    }
    tx.commit().await?;
    sqlx::query_as(&db.sql(&format!("{REQ_SELECT} WHERE r.id = ?"))).bind(request_id).fetch_one(db.pool()).await.map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(day: i64, a: &str, b: &str) -> Session {
        Session { weekday: day, start_time: a.into(), end_time: b.into(), booking_mode: "slot".into(), slot_minutes: 10, max_bookings: None }
    }

    #[test]
    fn weeks_and_times() {
        assert!(check_week(&[s(1, "09:00", "13:00"), s(1, "17:00", "20:00"), s(2, "09:00", "13:00")]).is_ok());
        assert!(check_week(&[s(1, "09:00", "13:00"), s(1, "12:30", "14:00")]).is_err(), "overlap");
        assert!(check_week(&[s(1, "13:00", "09:00")]).is_err());
        assert!(check_week(&[s(8, "09:00", "10:00")]).is_err());
        assert_eq!((token_letter("09:00"), token_letter("17:00")), ('M', 'E'));
        assert!(valid_date("2026-12-23") && !valid_date("23-12-2026"));
        let leave = TimeOffInput { kind: "leave".into(), from_date: "2027-01-02".into(), to_date: Some("2027-01-04".into()), ..Default::default() };
        assert_eq!(period(&leave).unwrap(), ("2027-01-02T00:00".into(), "2027-01-04T23:59".into()));
        let bad = TimeOffInput {
            kind: "blocked".into(),
            from_date: "2027-01-02".into(),
            from_time: Some("11:00".into()),
            to_time: Some("09:00".into()),
            ..Default::default()
        };
        assert!(period(&bad).is_err());
    }
}
