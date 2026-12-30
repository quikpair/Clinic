//! The queue (mock-up docs/mockups/queue-tv-kiosk.html, port step 4): today's tokens by doctor, Call next, Recall,
//! Not here, Urgent, Cancel token, the doctor's status (available, on break, running late, gone), waiting times, and
//! TVs and kiosks paired with a 6-digit code. Tables: today's `queues`, `queue_tokens`, `devices`.
//! Tokens are issued at check-in (encounters); starting and finishing the visit moves the token along there.

use super::encounters;
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::encounter::EncounterStatus;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Minutes a visit takes before a doctor has finished three today.
pub const DEFAULT_MINUTES: i64 = 10;

/// Order of the waiting line: urgent first, then by when they joined (a "Not here" joins again at the end).
const LINE: &str = "CASE WHEN t.priority = 'urgent' THEN 0 ELSE 1 END, COALESCE(t.requeued_at, t.issued_at), t.sequence";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Token {
    pub id: String,
    pub queue_id: String,
    pub token_no: String,
    pub status: String,
    pub priority: String,
    pub encounter_id: Option<String>,
    pub encounter_status: Option<String>,
    pub patient_id: String,
    pub patient_name: String,
    pub gender: Option<String>,
    #[serde(skip)]
    pub birth_date: Option<String>,
    #[sqlx(skip)]
    pub age: Option<i64>,
    pub called_at: Option<i64>,
    pub called_count: i64,
    pub issued_at: i64,
    pub requeued_at: Option<i64>,
}

const TOKEN: &str = "SELECT t.id, t.queue_id, t.token_no, t.status, t.priority, t.encounter_id, e.status AS encounter_status, t.patient_id, \
    p.full_name AS patient_name, p.gender, p.birth_date, t.called_at, t.called_count, t.issued_at, t.requeued_at \
    FROM queue_tokens t JOIN patients p ON p.id = t.patient_id LEFT JOIN encounters e ON e.id = t.encounter_id";

fn finish_token(mut t: Token) -> Token {
    t.age = t.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
    t.patient_name = super::patients::shown_name(&t.patient_name);
    t
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorQueue {
    pub queue_id: String,
    pub clinic_id: String,
    pub practitioner_id: Option<String>,
    pub doctor_name: String,
    pub room: Option<String>,
    /// available | break | late | done
    pub doctor_status: String,
    pub delay_minutes: Option<i64>,
    pub status_note: Option<String>,
    /// Called or with the doctor.
    pub now: Option<Token>,
    pub waiting: Vec<Token>,
    pub done: i64,
    pub minutes_each: i64,
    /// About how long the last one waiting will wait.
    pub wait_minutes: i64,
    /// Checked in but paying first (at billing): not called until paid.
    pub pay_first: usize,
}

#[derive(sqlx::FromRow)]
struct QueueRow {
    id: String,
    clinic_id: String,
    practitioner_id: Option<String>,
    doctor_name: Option<String>,
    room: Option<String>,
    doctor_status: String,
    delay_minutes: Option<i64>,
    status_note: Option<String>,
}

/// Waiting time for someone with `ahead` people before them.
pub fn wait_for(ahead: i64, minutes_each: i64, doctor_status: &str, delay: Option<i64>) -> i64 {
    let late = if doctor_status == "late" { delay.unwrap_or(0) } else { 0 };
    ahead * minutes_each + late
}

async fn minutes_each(db: &Db, queue_id: &str) -> Result<(i64, i64)> {
    let rows: Vec<(Option<i64>, Option<i64>)> =
        sqlx::query_as(&db.sql("SELECT started_at, completed_at FROM queue_tokens WHERE queue_id = ? AND status = 'completed' AND deleted_at IS NULL"))
            .bind(queue_id)
            .fetch_all(db.pool())
            .await?;
    let spans: Vec<i64> = rows.iter().filter_map(|(a, b)| Some((b.as_ref()? - a.as_ref()?) / 60_000)).filter(|m| *m >= 0).collect();
    let each = if spans.len() >= 3 { (spans.iter().sum::<i64>() / spans.len() as i64).clamp(1, 120) } else { DEFAULT_MINUTES };
    Ok((rows.len() as i64, each))
}

async fn build(db: &Db, q: QueueRow) -> Result<DoctorQueue> {
    let list: Vec<Token> = sqlx::query_as(&db.sql(&format!(
        "{TOKEN} WHERE t.queue_id = ? AND t.status IN ('waiting', 'called', 'acknowledged', 'in_consultation') AND t.deleted_at IS NULL ORDER BY {LINE}"
    )))
    .bind(&q.id)
    .fetch_all(db.pool())
    .await?;
    let list: Vec<Token> = list.into_iter().map(finish_token).collect();
    let now = list.iter().filter(|t| t.status != "waiting").max_by_key(|t| (t.status == "in_consultation", t.called_at.unwrap_or(0))).cloned();
    // Visits that must be paid first are not called until paid: they join the line once paid.
    let pay_first = list.iter().filter(|t| t.status == "waiting" && t.encounter_status.as_deref() == Some("planned")).count();
    let waiting: Vec<Token> = list.into_iter().filter(|t| t.status == "waiting" && t.encounter_status.as_deref() != Some("planned")).collect();
    let (done, each) = minutes_each(db, &q.id).await?;
    let wait_minutes = wait_for(waiting.len() as i64, each, &q.doctor_status, q.delay_minutes);
    Ok(DoctorQueue {
        queue_id: q.id,
        clinic_id: q.clinic_id,
        practitioner_id: q.practitioner_id,
        doctor_name: q.doctor_name.unwrap_or_else(|| "Queue".into()),
        room: q.room,
        doctor_status: q.doctor_status,
        delay_minutes: q.delay_minutes,
        status_note: q.status_note,
        now,
        waiting,
        done,
        minutes_each: each,
        wait_minutes,
        pay_first,
    })
}

const QUEUE: &str = "SELECT q.id, q.clinic_id, q.practitioner_id, d.name AS doctor_name, r.name AS room, q.doctor_status, q.delay_minutes, q.status_note \
    FROM queues q LEFT JOIN practitioners d ON d.id = q.practitioner_id \
    LEFT JOIN practitioner_clinics pc ON pc.practitioner_id = q.practitioner_id AND pc.clinic_id = q.clinic_id AND pc.deleted_at IS NULL \
    LEFT JOIN rooms r ON r.id = pc.room_id";

/// Today's queues (one per doctor with tokens today), at one clinic or all.
pub async fn board(db: &Db, clinic_id: Option<&str>, doctors: &[String]) -> Result<Vec<DoctorQueue>> {
    let rows: Vec<QueueRow> =
        sqlx::query_as(&db.sql(&format!("{QUEUE} WHERE q.date = ? AND (? IS NULL OR q.clinic_id = ?) AND q.deleted_at IS NULL ORDER BY d.name")))
            .bind(today())
            .bind(clinic_id)
            .bind(clinic_id)
            .fetch_all(db.pool())
            .await?;
    let mut out = Vec::new();
    for r in rows {
        if doctors.is_empty() || r.practitioner_id.as_ref().is_some_and(|p| doctors.contains(p)) {
            out.push(build(db, r).await?);
        }
    }
    Ok(out)
}

pub async fn one(db: &Db, queue_id: &str) -> Result<DoctorQueue> {
    let r: Option<QueueRow> = sqlx::query_as(&db.sql(&format!("{QUEUE} WHERE q.id = ?"))).bind(queue_id).fetch_optional(db.pool()).await?;
    build(db, r.ok_or(StoreError::NotFound)?).await
}

/// A doctor's own queue today (None: no tokens yet).
pub async fn of_doctor(db: &Db, practitioner_id: &str) -> Result<Option<DoctorQueue>> {
    let r: Option<QueueRow> =
        sqlx::query_as(&db.sql(&format!("{QUEUE} WHERE q.date = ? AND q.practitioner_id = ? AND q.deleted_at IS NULL ORDER BY q.updated_at DESC LIMIT 1")))
            .bind(today())
            .bind(practitioner_id)
            .fetch_optional(db.pool())
            .await?;
    match r {
        Some(r) => Ok(Some(build(db, r).await?)),
        None => Ok(None),
    }
}

async fn token_tx(tx: &mut Tx, id: &str) -> Result<Token> {
    let q = tx.sql(&format!("{TOKEN} WHERE t.id = ? AND t.deleted_at IS NULL"));
    let t: Option<Token> = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
    t.map(finish_token).ok_or(StoreError::NotFound)
}

/// A value for an UPDATE: text, or a number (Postgres refuses text for a BIGINT column).
enum V {
    T(Option<String>),
    N(i64),
}

fn text(s: impl Into<String>) -> V {
    V::T(Some(s.into()))
}

async fn update_token(tx: &mut Tx, id: &str, set: &str, binds: Vec<V>, what: &serde_json::Value) -> Result<()> {
    let q = tx.sql(&format!("UPDATE queue_tokens SET {set}, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q);
    for b in binds {
        query = match b {
            V::T(s) => query.bind(s),
            V::N(n) => query.bind(n),
        };
    }
    query.bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await?;
    tx.log("queue_tokens", id, "update", what).await
}

async fn set_current(tx: &mut Tx, queue_id: &str, token_id: Option<&str>) -> Result<()> {
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql("UPDATE queues SET current_token_id = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(token_id)
        .bind(hlc)
        .bind(dev)
        .bind(queue_id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("queues", queue_id, "update", &json!({"current_token_id": token_id})).await
}

/// Call the next waiting token (urgent first, then in order). A token called but not yet started must be started,
/// recalled or marked "Not here" first. Visits waiting to pay first are skipped over.
pub async fn call_next(db: &Db, queue_id: &str, user: Option<&str>) -> Result<DoctorQueue> {
    let mut tx = db.begin().await?;
    let q = tx.sql("SELECT token_no FROM queue_tokens WHERE queue_id = ? AND status IN ('called', 'acknowledged') AND deleted_at IS NULL LIMIT 1");
    let pending: Option<String> = sqlx::query_scalar(&q).bind(queue_id).fetch_optional(&mut *tx.tx).await?;
    if let Some(t) = pending {
        return Err(StoreError::Conflict(format!("{t} was called and has not come in. Start, Recall or Not here first.")));
    }
    let q = tx.sql(&format!(
        "SELECT t.id FROM queue_tokens t LEFT JOIN encounters e ON e.id = t.encounter_id WHERE t.queue_id = ? AND t.status = 'waiting' \
         AND (e.status IS NULL OR e.status <> 'planned') AND t.deleted_at IS NULL ORDER BY {LINE} LIMIT 1"
    ));
    let next: Option<String> = sqlx::query_scalar(&q).bind(queue_id).fetch_optional(&mut *tx.tx).await?;
    let next = next.ok_or_else(|| StoreError::Conflict("Nobody is waiting".into()))?;
    update_token(
        &mut tx,
        &next,
        "status = 'called', called_at = ?, called_count = called_count + 1, called_by = ?",
        vec![V::N(now_ms()), V::T(user.map(String::from))],
        &json!({"status": "called"}),
    )
    .await?;
    set_current(&mut tx, queue_id, Some(&next)).await?;
    tell_queue(&mut tx, queue_id, &next).await?;
    tx.commit().await?;
    one(db, queue_id).await
}

/// "It is your turn" to the called patient; "your turn is near" to those now 3 and 1 places from the front.
async fn tell_queue(tx: &mut Tx, queue_id: &str, called: &str) -> Result<()> {
    use super::patient_messages::{APPROACHING, Tell, tell};
    let (clinic_id, doctor): (String, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT q.clinic_id, d.name FROM queues q LEFT JOIN practitioners d ON d.id = q.practitioner_id WHERE q.id = ?"))
            .bind(queue_id)
            .fetch_one(&mut *tx.tx)
            .await?;
    let with = doctor.map(|d| format!(" with {d}")).unwrap_or_default();
    let q = tx.sql(&format!(
        "SELECT t.id, t.token_no, e.patient_id FROM queue_tokens t JOIN encounters e ON e.id = t.encounter_id WHERE t.queue_id = ? \
         AND (t.id = ? OR (t.status = 'waiting' AND e.status <> 'planned')) AND t.deleted_at IS NULL ORDER BY CASE WHEN t.id = ? THEN 0 ELSE 1 END, {LINE}"
    ));
    let line: Vec<(String, String, String)> = sqlx::query_as(&q).bind(queue_id).bind(called).bind(called).fetch_all(&mut *tx.tx).await?;
    for (i, (id, token, patient)) in line.iter().enumerate() {
        // Index 0 is the called token; a waiting token at index n has n - 1 people ahead of it.
        let (event, key) = if i == 0 {
            ("queue.token_called", format!("{id}:{}", now_ms()))
        } else if APPROACHING.contains(&(i - 1)) && i > 1 {
            ("queue.approaching", format!("{id}:{}", i - 1))
        } else {
            continue;
        };
        let detail = if i == 0 { format!("token {token}{with}") } else { format!("token {token}{with}, {} ahead of you", i - 1) };
        tell(tx, Tell { event, patient_id: patient, clinic_id: Some(&clinic_id), detail, key }).await?;
    }
    Ok(())
}

/// Call the same token again.
pub async fn recall(db: &Db, token_id: &str, user: Option<&str>) -> Result<Token> {
    let mut tx = db.begin().await?;
    let t = token_tx(&mut tx, token_id).await?;
    if !matches!(t.status.as_str(), "called" | "acknowledged") {
        return Err(StoreError::Conflict(format!("{} is not being called", t.token_no)));
    }
    update_token(
        &mut tx,
        token_id,
        "called_at = ?, called_count = called_count + 1, called_by = ?",
        vec![V::N(now_ms()), V::T(user.map(String::from))],
        &json!({"recalled": true}),
    )
    .await?;
    let t = token_tx(&mut tx, token_id).await?;
    tx.commit().await?;
    Ok(t)
}

/// The called patient did not come: back to the end of the line once (no longer urgent); the second time they are marked absent.
pub async fn not_here(db: &Db, token_id: &str) -> Result<Token> {
    let mut tx = db.begin().await?;
    let t = token_tx(&mut tx, token_id).await?;
    if !matches!(t.status.as_str(), "called" | "acknowledged") {
        return Err(StoreError::Conflict(format!("{} is not being called", t.token_no)));
    }
    if t.requeued_at.is_some() {
        update_token(&mut tx, token_id, "status = 'absent', reason = ?", vec![text("Not here when called twice")], &json!({"status": "absent"})).await?;
    } else {
        update_token(
            &mut tx,
            token_id,
            "status = 'waiting', priority = 'normal', requeued_at = ?",
            vec![V::N(now_ms())],
            &json!({"status": "waiting", "requeued": true}),
        )
        .await?;
    }
    set_current(&mut tx, &t.queue_id, None).await?;
    let t = token_tx(&mut tx, token_id).await?;
    tx.commit().await?;
    Ok(t)
}

/// The patient goes in: the visit starts (with the doctor) and the token shows "in consultation".
pub async fn start(db: &Db, token_id: &str, user: Option<&str>) -> Result<Token> {
    let mut tx = db.begin().await?;
    let t = token_tx(&mut tx, token_id).await?;
    if !matches!(t.status.as_str(), "called" | "acknowledged" | "waiting") {
        return Err(StoreError::Conflict(format!("{} is {}", t.token_no, t.status.replace('_', " "))));
    }
    match (t.encounter_id.as_deref(), t.encounter_status.as_deref()) {
        (Some(_), Some("planned")) => return Err(StoreError::Conflict("This visit is waiting to pay first".into())),
        (Some(e), _) => encounters::set_status(&mut tx, e, EncounterStatus::InProgress, user).await?,
        (None, _) => {
            update_token(&mut tx, token_id, "status = 'in_consultation', started_at = ?", vec![V::N(now_ms())], &json!({"status": "in_consultation"})).await?
        }
    }
    set_current(&mut tx, &t.queue_id, Some(token_id)).await?;
    let t = token_tx(&mut tx, token_id).await?;
    tx.commit().await?;
    Ok(t)
}

/// The patient came out: for a doctor who writes on paper and does not use the Consult page. The visit is finished
/// and goes to billing.
pub async fn done(db: &Db, token_id: &str, user: Option<&str>) -> Result<Token> {
    let mut tx = db.begin().await?;
    let t = token_tx(&mut tx, token_id).await?;
    if t.status != "in_consultation" {
        return Err(StoreError::Conflict(format!("{} is not with the doctor", t.token_no)));
    }
    match t.encounter_id.as_deref() {
        Some(e) => encounters::finish(&mut tx, e, &encounters::Finish::default(), user).await?,
        None => update_token(&mut tx, token_id, "status = 'completed', completed_at = ?", vec![V::N(now_ms())], &json!({"status": "completed"})).await?,
    }
    let t = token_tx(&mut tx, token_id).await?;
    tx.commit().await?;
    Ok(t)
}

/// Urgent tokens are called first.
pub async fn set_urgent(db: &Db, token_id: &str, urgent: bool) -> Result<Token> {
    let mut tx = db.begin().await?;
    let t = token_tx(&mut tx, token_id).await?;
    if t.status != "waiting" {
        return Err(StoreError::Conflict(format!("{} is no longer waiting", t.token_no)));
    }
    update_token(&mut tx, token_id, "priority = ?", vec![text(if urgent { "urgent" } else { "normal" })], &json!({"urgent": urgent})).await?;
    let t = token_tx(&mut tx, token_id).await?;
    tx.commit().await?;
    Ok(t)
}

/// The patient left before being seen: the token and the visit are cancelled.
pub async fn cancel(db: &Db, token_id: &str, reason: &str, user: Option<&str>) -> Result<Token> {
    let mut tx = db.begin().await?;
    let t = token_tx(&mut tx, token_id).await?;
    if !matches!(t.status.as_str(), "waiting" | "called" | "acknowledged") {
        return Err(StoreError::Conflict(format!("{} cannot be cancelled now", t.token_no)));
    }
    match t.encounter_id.as_deref() {
        Some(e) => encounters::set_status(&mut tx, e, EncounterStatus::Cancelled, user).await?,
        None => update_token(&mut tx, token_id, "status = 'cancelled'", vec![], &json!({"status": "cancelled"})).await?,
    }
    let reason = Some(reason.trim().to_owned()).filter(|r| !r.is_empty());
    update_token(&mut tx, token_id, "reason = ?", vec![V::T(reason)], &json!({"reason": true})).await?;
    let t = token_tx(&mut tx, token_id).await?;
    tx.commit().await?;
    Ok(t)
}

#[derive(Debug, Clone, Deserialize)]
pub struct DoctorStatus {
    /// available | break | late | done
    pub status: String,
    #[serde(default)]
    pub delay_minutes: Option<i64>,
    /// e.g. "back 11:30"
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn set_doctor_status(db: &Db, queue_id: &str, s: &DoctorStatus) -> Result<DoctorQueue> {
    if !matches!(s.status.as_str(), "available" | "break" | "late" | "done") {
        return Err(StoreError::Invalid("Available, on break, running late or gone for the day".into()));
    }
    let delay = if s.status == "late" {
        Some(s.delay_minutes.filter(|m| (1..=240).contains(m)).ok_or_else(|| StoreError::Invalid("How many minutes late? (1–240)".into()))?)
    } else {
        None
    };
    let note = s.note.as_deref().map(str::trim).filter(|n| !n.is_empty() && s.status == "break").map(|n| n.chars().take(60).collect::<String>());
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    let n = sqlx::query(&tx.sql(
        "UPDATE queues SET doctor_status = ?, delay_minutes = ?, status_note = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND deleted_at IS NULL",
    ))
    .bind(&s.status)
    .bind(delay)
    .bind(&note)
    .bind(hlc)
    .bind(dev)
    .bind(queue_id)
    .execute(&mut *tx.tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(StoreError::NotFound);
    }
    tx.log("queues", queue_id, "update", &json!({"doctor_status": s.status})).await?;
    tx.commit().await?;
    one(db, queue_id).await
}

// ---------------------------------------------------------------- TVs and kiosks

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Device {
    pub id: String,
    pub clinic_id: String,
    pub clinic_name: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub settings: Option<String>,
    pub status: String,
    pub pairing_expires_at: Option<i64>,
    pub paired_at: Option<i64>,
    pub last_seen_at: Option<i64>,
}

impl Device {
    /// The doctors a TV shows (empty: everyone at its clinic).
    pub fn doctors(&self) -> Vec<String> {
        self.settings
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .and_then(|v| v["doctors"].as_array().cloned())
            .map(|a| a.into_iter().filter_map(|d| d.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }
}

/// What a kiosk may do (Settings › Devices), kept in the device's `settings` with its doctors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KioskRules {
    /// People without a booking may take a token.
    pub walk_ins: bool,
    /// Someone new on the number may register.
    pub register: bool,
    /// Offer to print the token on the tablet's printer.
    pub slips: bool,
    /// For walk-ins; empty: every doctor at the clinic.
    pub doctors: Vec<String>,
}

impl Default for KioskRules {
    fn default() -> KioskRules {
        KioskRules { walk_ins: false, register: false, slips: true, doctors: vec![] }
    }
}

/// What a TV shows (Settings › Devices), kept in the device's `settings`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TvRules {
    /// Empty: every doctor at the clinic.
    pub doctors: Vec<String>,
    /// One line that runs along the bottom, e.g. the clinic's hours.
    pub ticker: Option<String>,
}

impl Device {
    pub fn tv_rules(&self) -> TvRules {
        self.settings.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }

    pub fn rules(&self) -> KioskRules {
        self.settings.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }
}

const DEVICE: &str = "SELECT d.id, d.clinic_id, c.name AS clinic_name, d.type, d.name, d.settings, d.status, d.pairing_expires_at, d.paired_at, d.last_seen_at \
    FROM devices d JOIN clinics c ON c.id = d.clinic_id";

fn hash(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub async fn devices(db: &Db, clinic_ids: Option<&[String]>) -> Result<Vec<Device>> {
    let all: Vec<Device> = sqlx::query_as(&db.sql(&format!("{DEVICE} WHERE d.status <> 'revoked' AND d.deleted_at IS NULL ORDER BY c.name, d.type, d.name")))
        .fetch_all(db.pool())
        .await?;
    Ok(all.into_iter().filter(|d| clinic_ids.is_none_or(|c| c.contains(&d.clinic_id))).collect())
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewDevice {
    pub clinic_id: String,
    /// tv | kiosk | attendance
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub doctors: Vec<String>,
}

/// Add a TV or kiosk. Returns it with a pairing code (10 minutes) to type on the device.
pub async fn add_device(db: &Db, d: &NewDevice, code: &str, user: Option<&str>) -> Result<(Device, String)> {
    if !matches!(d.kind.as_str(), "tv" | "kiosk" | "attendance") {
        return Err(StoreError::Invalid("A TV, a kiosk or an attendance screen".into()));
    }
    let name = d.name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("Name the device, e.g. Waiting room TV".into()));
    }
    let id = clinicflow_domain::new_id();
    let mut tx = db.begin().await?;
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO devices (id, clinic_id, type, name, settings, status, pairing_code_hash, pairing_expires_at, created_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?, 1, ?, ?)",
    ))
    .bind(&id)
    .bind(&d.clinic_id)
    .bind(&d.kind)
    .bind(name)
    .bind(json!({"doctors": d.doctors}).to_string())
    .bind(hash(code))
    .bind(now_ms() + 600_000)
    .bind(user)
    .bind(now_ms())
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("devices", &id, "insert", &json!({"type": d.kind, "name": name})).await?;
    tx.commit().await?;
    Ok((device(db, &id).await?, code.to_owned()))
}

pub async fn device(db: &Db, id: &str) -> Result<Device> {
    let d: Option<Device> = sqlx::query_as(&db.sql(&format!("{DEVICE} WHERE d.id = ? AND d.deleted_at IS NULL"))).bind(id).fetch_optional(db.pool()).await?;
    d.ok_or(StoreError::NotFound)
}

async fn set_device(db: &Db, id: &str, set: &str, binds: Vec<V>, what: serde_json::Value) -> Result<()> {
    let mut tx = db.begin().await?;
    let q = tx.sql(&format!("UPDATE devices SET {set}, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND deleted_at IS NULL"));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q);
    for b in binds {
        query = match b {
            V::T(s) => query.bind(s),
            V::N(n) => query.bind(n),
        };
    }
    query.bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await?;
    tx.log("devices", id, "update", &what).await?;
    tx.commit().await
}

/// A new pairing code; the device signs out until it is typed again.
pub async fn new_code(db: &Db, id: &str, code: &str) -> Result<Device> {
    set_device(
        db,
        id,
        "status = 'pending', pairing_code_hash = ?, pairing_expires_at = ?, token_hash = NULL",
        vec![text(hash(code)), V::N(now_ms() + 600_000)],
        json!({"status": "pending"}),
    )
    .await?;
    device(db, id).await
}

pub async fn set_kiosk_rules(db: &Db, id: &str, r: &KioskRules) -> Result<Device> {
    let d = device(db, id).await?;
    if d.kind != "kiosk" || d.status == "revoked" {
        return Err(StoreError::NotFound);
    }
    let v = json!(r);
    set_device(db, id, "settings = ?", vec![text(v.to_string())], json!({"settings": v})).await?;
    device(db, id).await
}

pub async fn set_tv_rules(db: &Db, id: &str, r: &TvRules) -> Result<Device> {
    let d = device(db, id).await?;
    if d.kind != "tv" || d.status == "revoked" {
        return Err(StoreError::NotFound);
    }
    let ticker = r.ticker.as_deref().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty());
    if ticker.as_deref().is_some_and(|t| t.chars().count() > 200) {
        return Err(StoreError::Invalid("The running text can have 200 letters at most".into()));
    }
    let v = json!(TvRules { doctors: r.doctors.clone(), ticker });
    set_device(db, id, "settings = ?", vec![text(v.to_string())], json!({"settings": v})).await?;
    device(db, id).await
}

#[derive(Debug, Clone, Serialize)]
pub struct KioskDoctor {
    pub id: String,
    pub name: String,
    pub speciality: Option<String>,
    pub fee: Option<i64>,
    pub waiting: usize,
}

/// Doctors a walk-in may choose at this kiosk; not those who are done for today.
pub async fn kiosk_doctors(db: &Db, d: &Device) -> Result<Vec<KioskDoctor>> {
    let allowed = d.doctors();
    let queues = board(db, Some(&d.clinic_id), &[]).await?;
    Ok(super::encounters::practitioners(db, Some(&d.clinic_id))
        .await?
        .into_iter()
        .filter(|p| allowed.is_empty() || allowed.contains(&p.id))
        .filter_map(|p| {
            let q = queues.iter().find(|q| q.practitioner_id.as_deref() == Some(p.id.as_str()));
            (q.is_none_or(|q| q.doctor_status != "done")).then(|| KioskDoctor {
                waiting: q.map_or(0, |q| q.waiting.len()),
                id: p.id,
                name: p.name,
                speciality: p.speciality,
                fee: p.consultation_fee,
            })
        })
        .collect())
}

/// "Fathima Beevi" → "Fathima B.": others can see a kiosk's screen.
pub fn private_name(full: &str) -> String {
    let words: Vec<&str> = full.split_whitespace().collect();
    match words.as_slice() {
        [] => "Unknown".into(),
        [one] => (*one).into(),
        [first, .., last] => format!("{first} {}.", last.chars().next().unwrap_or_default().to_uppercase()),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WalkIn {
    pub practitioner_id: String,
    /// Someone on the number, or else the details of someone new.
    pub patient_id: Option<String>,
    pub name: String,
    pub age: Option<i64>,
    pub gender: Option<String>,
}

/// A walk-in at the kiosk, for the phone that passed its code. Pressing twice gives the same visit.
pub async fn walk_in(db: &Db, d: &Device, phone: &str, w: &WalkIn) -> Result<super::encounters::EncounterRow> {
    let rules = d.rules();
    let desk = || StoreError::Invalid("Please see the front desk.".into());
    if !rules.walk_ins {
        return Err(desk());
    }
    if !kiosk_doctors(db, d).await?.iter().any(|p| p.id == w.practitioner_id) {
        return Err(StoreError::Invalid("Choose a doctor".into()));
    }
    let people = super::patients::by_phone(db, phone).await?;
    let known = match w.patient_id.as_deref().filter(|p| !p.is_empty()) {
        Some(id) => Some(people.iter().find(|p| p.id == id).ok_or_else(desk)?.id.clone()),
        None if !rules.register => return Err(desk()),
        None => {
            let name = w.name.split_whitespace().collect::<Vec<_>>().join(" ");
            let gender = w.gender.as_deref().and_then(super::patients::gender);
            if name.chars().count() < 2 || name.chars().count() > 100 || !w.age.is_some_and(|a| (0..=120).contains(&a)) || gender.is_none() {
                return Err(StoreError::Invalid("Fill in the name, age, and male or female".into()));
            }
            // Registered already on this number: the same person, not a second record.
            people.iter().find(|p| p.name.eq_ignore_ascii_case(&name) && p.age.zip(w.age).is_none_or(|(a, b)| (a - b).abs() <= 1)).map(|p| p.id.clone())
        }
    };
    if let Some(p) = &known {
        let open: Option<String> = sqlx::query_scalar(&db.sql(
            "SELECT id FROM encounters WHERE patient_id = ? AND practitioner_id = ? AND clinic_id = ? AND visit_date = ? AND status IN ('planned', 'arrived') \
             AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 1",
        ))
        .bind(p)
        .bind(&w.practitioner_id)
        .bind(&d.clinic_id)
        .bind(today())
        .fetch_optional(db.pool())
        .await?;
        if let Some(id) = open {
            return super::encounters::get(db, &id).await;
        }
    }
    let mut tx = db.begin().await?;
    let patient_id = match known {
        Some(id) => id,
        None => {
            let new = super::patients::NewPatient {
                name: w.name.trim().into(),
                phone: Some(phone.into()),
                age: w.age,
                gender: w.gender.clone(),
                ..Default::default()
            };
            super::patients::create(&mut tx, &new, Some(&d.clinic_id), None).await?.id
        }
    };
    let c = super::encounters::CheckIn {
        patient_id,
        practitioner_id: w.practitioner_id.clone(),
        clinic_id: Some(d.clinic_id.clone()),
        reason: String::new(),
        pay_first: false,
        charges: vec![],
        follow_up: false,
    };
    let e = super::encounters::check_in(&mut tx, &c, None).await?;
    tx.commit().await?;
    Ok(e)
}

/// Unpair at once.
pub async fn remove_device(db: &Db, id: &str) -> Result<()> {
    set_device(db, id, "status = 'revoked', token_hash = NULL, pairing_code_hash = NULL", vec![], json!({"status": "revoked"})).await
}

/// The device typed its code: it gets a secret it keeps (only its hash is stored).
pub async fn pair(db: &Db, code: &str, secret: &str) -> Result<Device> {
    let found: Option<(String, i64)> =
        sqlx::query_as(&db.sql("SELECT id, pairing_expires_at FROM devices WHERE pairing_code_hash = ? AND status = 'pending' AND deleted_at IS NULL"))
            .bind(hash(code.trim()))
            .fetch_optional(db.pool())
            .await?;
    let (id, expires) = found.ok_or_else(|| StoreError::Invalid("That code is not right. Check it in Settings › Devices.".into()))?;
    if expires < now_ms() {
        return Err(StoreError::Invalid("The code has expired. Make a new one in Settings › Devices.".into()));
    }
    set_device(
        db,
        &id,
        "status = 'active', pairing_code_hash = NULL, pairing_expires_at = NULL, token_hash = ?, paired_at = ?, last_seen_at = ?",
        vec![text(hash(secret)), V::N(now_ms()), V::N(now_ms())],
        json!({"status": "active"}),
    )
    .await?;
    device(db, &id).await
}

/// The paired device for a secret. Marks it seen (at most once a minute, so TVs polling do not flood the log).
pub async fn device_by_secret(db: &Db, secret: &str) -> Result<Device> {
    let id: Option<(String, Option<i64>)> =
        sqlx::query_as(&db.sql("SELECT id, last_seen_at FROM devices WHERE token_hash = ? AND status = 'active' AND deleted_at IS NULL"))
            .bind(hash(secret))
            .fetch_optional(db.pool())
            .await?;
    let (id, seen) = id.ok_or(StoreError::NotFound)?;
    if seen.is_none_or(|s| now_ms() - s > 60_000) {
        // Not a synced change worth logging: last seen is local information.
        sqlx::query(&db.sql("UPDATE devices SET last_seen_at = ? WHERE id = ?")).bind(now_ms()).bind(&id).execute(db.pool()).await?;
    }
    device(db, &id).await
}

/// What a TV shows: tokens only, never names.
#[derive(Debug, Clone, Serialize)]
pub struct TvColumn {
    pub doctor_name: String,
    pub room: Option<String>,
    pub doctor_status: String,
    pub delay_minutes: Option<i64>,
    pub status_note: Option<String>,
    pub now: Option<String>,
    /// When the current token was (last) called: the TV flashes and chimes when this changes.
    pub called_at: Option<i64>,
    pub next: Vec<String>,
    pub waiting: usize,
}

pub async fn tv(db: &Db, d: &Device) -> Result<Vec<TvColumn>> {
    Ok(board(db, Some(&d.clinic_id), &d.doctors())
        .await?
        .into_iter()
        .map(|q| TvColumn {
            doctor_name: q.doctor_name,
            room: q.room,
            doctor_status: q.doctor_status,
            delay_minutes: q.delay_minutes,
            status_note: q.status_note,
            called_at: q.now.as_ref().and_then(|t| t.called_at),
            now: q.now.map(|t| t.token_no),
            next: q.waiting.iter().take(4).map(|t| t.token_no.clone()).collect(),
            waiting: q.waiting.len(),
        })
        .collect())
}

/// Where a checked-in patient stands: their token, how many are ahead, about how long.
#[derive(Debug, Clone, Serialize)]
pub struct Place {
    pub token: String,
    pub doctor_name: String,
    pub room: Option<String>,
    pub ahead: i64,
    pub wait_minutes: i64,
}

pub async fn place_of(db: &Db, encounter_id: &str) -> Result<Place> {
    let (qid, tid): (String, String) = sqlx::query_as(&db.sql("SELECT queue_id, id FROM queue_tokens WHERE encounter_id = ? AND deleted_at IS NULL"))
        .bind(encounter_id)
        .fetch_one(db.pool())
        .await?;
    let q = one(db, &qid).await?;
    let ahead = q.waiting.iter().position(|t| t.id == tid).unwrap_or(q.waiting.len()) as i64 + q.now.is_some() as i64;
    let token = q.waiting.iter().find(|t| t.id == tid).map(|t| t.token_no.clone()).unwrap_or_default();
    Ok(Place { token, doctor_name: q.doctor_name, room: q.room, ahead, wait_minutes: wait_for(ahead, q.minutes_each, &q.doctor_status, q.delay_minutes) })
}
