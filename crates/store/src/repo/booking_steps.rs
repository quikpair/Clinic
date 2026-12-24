//! Booking steps (mock-up docs/mockups/booking-steps.html, port step 13): the steps staff publish, one patient going
//! through them (web page, WhatsApp form, WhatsApp chat: the same rules), and paying in advance: the time is kept
//! while the patient pays, then booked or given back.

use super::bookings::{self as bk, Appointment, How, OnlineBook, OnlineDoctor};
use super::lab::{V, insert, update};
use super::{billing, encounters, patients};
use crate::{Db, Result, StoreError, Tx, now_ms, outbox, today};
use clinicflow_domain::Paise;
use clinicflow_domain::billing::Line;
use clinicflow_domain::booking::{add_days, weekday};
use clinicflow_domain::booking_steps::{self as rules, Answer, Block, Confirmation, Screen, Steps, clip};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- the published steps

/// What patients go through now. `version_id` None: nothing published, the built-in steps.
#[derive(Debug, Clone, Serialize)]
pub struct Live {
    pub version_id: Option<String>,
    pub steps: Steps,
}

#[derive(sqlx::FromRow)]
struct FormRow {
    id: String,
    draft: String,
    published_version_id: Option<String>,
}

async fn form_row(db: &Db, clinic_id: Option<&str>) -> Result<Option<FormRow>> {
    let q = db.sql("SELECT id, draft, published_version_id FROM booking_forms WHERE COALESCE(clinic_id, '') = ? AND deleted_at IS NULL ORDER BY id LIMIT 1");
    Ok(sqlx::query_as(&q).bind(clinic_id.unwrap_or("")).fetch_optional(db.pool()).await?)
}

pub async fn version(db: &Db, id: &str) -> Result<Live> {
    let q = db.sql("SELECT steps FROM booking_form_versions WHERE id = ?");
    let s: String = sqlx::query_scalar(&q).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    Ok(Live { version_id: Some(id.to_owned()), steps: serde_json::from_str(&s).map_err(|e| StoreError::Invalid(e.to_string()))? })
}

/// The steps a clinic uses: its own, else the company's, else the built-in ones.
pub async fn live(db: &Db, clinic_id: Option<&str>) -> Result<Live> {
    for c in [clinic_id, None] {
        if let Some(v) = form_row(db, c).await?.and_then(|f| f.published_version_id) {
            return version(db, &v).await;
        }
    }
    Ok(Live { version_id: None, steps: rules::built_in() })
}

pub async fn live_or(db: &Db, version_id: Option<&str>) -> Result<Live> {
    match version_id {
        Some(v) => version(db, v).await,
        None => Ok(Live { version_id: None, steps: rules::built_in() }),
    }
}

/// For the settings screen: the draft, and what patients see now.
#[derive(Debug, Clone, Serialize)]
pub struct Form {
    /// This clinic (or the company) has steps of its own.
    pub own: bool,
    pub draft: Steps,
    pub live: Live,
    pub changed: bool,
}

pub async fn form(db: &Db, clinic_id: Option<&str>) -> Result<Form> {
    let live = live(db, clinic_id).await?;
    let row = form_row(db, clinic_id).await?;
    let draft: Steps = row.as_ref().and_then(|r| serde_json::from_str(&r.draft).ok()).unwrap_or_else(|| live.steps.clone());
    Ok(Form { own: row.is_some(), changed: row.is_some() && (draft != live.steps || row.is_some_and(|r| r.published_version_id.is_none())), draft, live })
}

/// Save the draft; with `publish`, patients get it from now on. Returns the published version.
pub async fn save(db: &Db, clinic_id: Option<&str>, steps: &Steps, publish: bool, user: &str) -> Result<Option<String>> {
    if publish {
        rules::check(steps).map_err(StoreError::Invalid)?;
    }
    if steps.blocks.len() > 30 {
        return Err(StoreError::Invalid("Too many steps".into()));
    }
    let text = serde_json::to_string(steps).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let row = form_row(db, clinic_id).await?;
    let mut tx = db.begin().await?;
    let id = match &row {
        Some(r) => {
            update(&mut tx, "booking_forms", &r.id, &[("draft", V::T(Some(&text)))]).await?;
            r.id.clone()
        }
        None => {
            let id = new_id();
            insert(&mut tx, "booking_forms", &id, &[("clinic_id", V::T(clinic_id)), ("draft", V::T(Some(&text)))]).await?;
            id
        }
    };
    let mut made = None;
    if publish {
        let v = new_id();
        let cols =
            [("booking_form_id", V::T(Some(&id))), ("steps", V::T(Some(&text))), ("published_by", V::T(Some(user))), ("created_at", V::N(Some(now_ms())))];
        insert(&mut tx, "booking_form_versions", &v, &cols).await?;
        update(&mut tx, "booking_forms", &id, &[("published_version_id", V::T(Some(&v)))]).await?;
        made = Some(v);
    }
    tx.commit().await?;
    Ok(made)
}

/// A clinic goes back to the company's steps; the company to the built-in ones.
pub async fn remove(db: &Db, clinic_id: Option<&str>) -> Result<()> {
    let r = form_row(db, clinic_id).await?.ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    update(&mut tx, "booking_forms", &r.id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await
}

/// Clinics that use a version now (every one of them for the company's steps, less those with their own).
pub async fn clinics_of(db: &Db, version_id: &str) -> Result<Vec<String>> {
    let mut out = vec![];
    for c in clinics(db).await? {
        if live(db, Some(&c.id)).await?.version_id.as_deref() == Some(version_id) {
            out.push(c.id);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Clinic {
    pub id: String,
    pub name: String,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub map_url: Option<String>,
}

pub async fn clinics(db: &Db) -> Result<Vec<Clinic>> {
    let mut all: Vec<Clinic> =
        sqlx::query_as("SELECT id, name, address, phone, map_url FROM clinics WHERE status = 'active' AND deleted_at IS NULL ORDER BY name")
            .fetch_all(db.pool())
            .await?;
    for c in &mut all {
        // Kept as JSON: line1, city, state, postal_code.
        if let Some(v) = c.address.as_deref().and_then(|a| serde_json::from_str::<Value>(a).ok()) {
            let parts: Vec<&str> = ["line1", "city", "postal_code"].iter().filter_map(|k| v[*k].as_str()).map(str::trim).filter(|s| !s.is_empty()).collect();
            c.address = (!parts.is_empty()).then(|| parts.join(", "));
        }
    }
    Ok(all)
}

// ---------------------------------------------------------------- money asked with a booking

/// What a patient is asked to pay when booking.
#[derive(Debug, Clone, Serialize)]
pub struct Quote {
    pub amount: i64,
    /// The booking waits for it.
    pub required: bool,
    pub hold_minutes: i64,
    /// Added when the patient bears the cost of paying online.
    pub fee: i64,
}

/// None: no payment step, or this doctor takes no fee.
pub async fn quote(db: &Db, blocks: &[Block], doctor: &OnlineDoctor) -> Result<Option<Quote>> {
    let Some(p) = rules::find(blocks, "payment") else { return Ok(None) };
    let mut conn = db.pool().acquire().await?;
    let Some(c) = encounters::consultation(db, &mut conn, &doctor.clinic_id, &doctor.id, &doctor.name, false).await? else { return Ok(None) };
    let total = clinicflow_domain::billing::totals(&[line(&c)], 0).map_err(|e| StoreError::Invalid(e.to_string()))?.total.0;
    let v = p.value.unwrap_or(0);
    let amount = match p.amount.as_str() {
        "fixed" => v.min(total),
        // Whole rupees, like every bill.
        "percent" => (total * v / 100 + 50) / 100 * 100,
        _ => total,
    }
    .min(total);
    let fee = super::pay_online::patient_fee(db, amount).await?;
    Ok((amount >= 100).then(|| Quote { amount, fee, required: p.required, hold_minutes: p.hold_minutes.unwrap_or(rules::HOLD_MINUTES).clamp(15, 120) }))
}

fn line(c: &encounters::Consultation) -> Line {
    Line { name: c.description.clone(), unit_price: Paise(c.amount), qty: 1, gst_pct: c.tax_rate, price_includes_gst: false }
}

/// The visit's bill, made with the booking so the money has something to be paid on.
pub(crate) async fn bill(tx: &mut Tx, a: &Appointment, q: &Quote, conversation: Option<&str>) -> Result<()> {
    if a.invoice_id.is_some() {
        return Ok(());
    }
    let db = tx.db().clone();
    let c = encounters::consultation(&db, &mut tx.tx, &a.clinic_id, &a.practitioner_id, &a.doctor_name, false)
        .await?
        .ok_or_else(|| StoreError::Conflict("The doctor's fee has changed. Please book again.".into()))?;
    let h = billing::Header {
        source_module: "reception",
        clinic_id: &a.clinic_id,
        patient_id: Some(&a.patient_id),
        encounter_id: None,
        credit_account_id: None,
        discount_pct: 0,
        user_id: "",
    };
    let l = billing::LineIn {
        line: line(&c),
        service_id: c.service_id.clone(),
        medicine_id: None,
        batch_id: None,
        practitioner_id: Some(a.practitioner_id.clone()),
        health_package_id: None,
    };
    let (invoice, _, _) = billing::issue_invoice(tx, None, &h, &[l]).await?;
    update(tx, "appointments", &a.id, &[("invoice_id", V::T(Some(&invoice)))]).await?;
    let q2 =
        tx.sql("INSERT INTO appointment_payments (appointment_id, conversation_id, required, amount, status, created_at) VALUES (?, ?, ?, ?, 'waiting', ?)");
    sqlx::query(&q2).bind(&a.id).bind(conversation).bind(super::flag(q.required)).bind(q.amount).bind(now_ms()).execute(&mut *tx.tx).await?;
    tx.touch("appointment_payments");
    Ok(())
}

/// The payment asked for with a booking.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Asked {
    pub appointment_id: String,
    pub payment_request_id: Option<String>,
    pub amount: i64,
    pub invoice_id: Option<String>,
    pub starts_at: String,
    pub hold_expires_at: Option<i64>,
    pub status: String,
}

const ASKED: &str = "SELECT ap.appointment_id, ap.payment_request_id, ap.amount, a.invoice_id, a.starts_at, a.hold_expires_at, a.status \
    FROM appointment_payments ap JOIN appointments a ON a.id = ap.appointment_id";

pub async fn asked(db: &Db, appointment_id: &str) -> Result<Option<Asked>> {
    Ok(sqlx::query_as(&db.sql(&format!("{ASKED} WHERE ap.appointment_id = ?"))).bind(appointment_id).fetch_optional(db.pool()).await?)
}

pub async fn keep_request(db: &Db, appointment_id: &str, request_id: &str) -> Result<()> {
    let q = db.sql("UPDATE appointment_payments SET payment_request_id = ? WHERE appointment_id = ?");
    sqlx::query(&q).bind(request_id).bind(appointment_id).execute(db.pool()).await?;
    Ok(())
}

/// Bookings of this server whose time to pay is over.
pub async fn holds_over(db: &Db) -> Result<Vec<Asked>> {
    let q =
        db.sql(&format!("{ASKED} WHERE ap.status = 'waiting' AND a.status = 'pending_payment' AND a.hold_expires_at <= ? ORDER BY a.hold_expires_at LIMIT 50"));
    Ok(sqlx::query_as(&q).bind(now_ms()).fetch_all(db.pool()).await?)
}

async fn news(tx: &mut Tx, appointment_id: &str, what: &str) -> Result<bool> {
    let c: Option<Option<String>> = sqlx::query_scalar(&tx.sql("SELECT conversation_id FROM appointment_payments WHERE appointment_id = ?"))
        .bind(appointment_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let Some(conv) = c.flatten() else { return Ok(false) };
    let p = json!({"conversation_id": conv, "appointment_id": appointment_id, "news": what});
    outbox::enqueue(tx, "whatsapp.booking_news", &format!("booking.news:{appointment_id}:{what}"), &p).await?;
    Ok(true)
}

/// Give the time back: it was not paid. True when it was still waiting.
pub async fn release(db: &Db, appointment_id: &str, why: &str) -> Result<bool> {
    let mut tx = db.begin().await?;
    let a = bk::get_tx(&mut tx, appointment_id).await?;
    if a.status != "pending_payment" {
        return Ok(false);
    }
    if a.paid_in_advance.unwrap_or(0) > 0 {
        // Paid another way meanwhile, at the desk.
        confirm(&mut tx, &a, "Paid at the clinic").await?;
        tx.commit().await?;
        return Ok(false);
    }
    bk::set_status(&mut tx, &a, "cancelled", None, Some(why)).await?;
    // Never a booking, so not one of the month's.
    update(&mut tx, "appointments", &a.id, &[("counted_in_usage_period", V::T(None))]).await?;
    let q = tx.sql("UPDATE appointment_payments SET status = 'over' WHERE appointment_id = ?");
    sqlx::query(&q).bind(&a.id).execute(&mut *tx.tx).await?;
    if a.token_number.is_none() {
        bk::offer_freed(&mut tx, &a).await?;
    }
    news(&mut tx, &a.id, "over").await?;
    tx.commit().await?;
    Ok(true)
}

async fn confirm(tx: &mut Tx, a: &Appointment, why: &str) -> Result<()> {
    bk::set_status(tx, a, "booked", None, Some(why)).await?;
    let a = bk::get_tx(tx, &a.id).await?;
    let told = news(tx, &a.id, "booked").await?;
    bk::booked_online(tx, &a, !told).await
}

/// A payment request was paid (inside that payment's transaction). Returns what staff should know when the booking
/// it was for is already gone.
pub(crate) async fn paid(tx: &mut Tx, request_id: &str) -> Result<Option<String>> {
    let id: Option<String> = sqlx::query_scalar(&tx.sql("SELECT appointment_id FROM appointment_payments WHERE payment_request_id = ?"))
        .bind(request_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let Some(id) = id else { return Ok(None) };
    let q = tx.sql("UPDATE appointment_payments SET status = 'paid' WHERE appointment_id = ?");
    sqlx::query(&q).bind(&id).execute(&mut *tx.tx).await?;
    let a = bk::get_tx(tx, &id).await?;
    match a.status.as_str() {
        "pending_payment" => confirm(tx, &a, "Paid online").await.map(|()| None),
        "cancelled" => {
            news(tx, &id, "late").await?;
            Ok(Some(format!("{} paid for booking {} after its time was given back.", a.patient_name, a.appointment_no)))
        }
        _ => news(tx, &id, "paid").await.map(|_| None),
    }
}

// ---------------------------------------------------------------- one patient going through the steps

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub age: Option<i64>,
    pub gender: Option<String>,
}

/// What was answered so far.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub clinic_id: Option<String>,
    /// More than one: the patient chooses.
    pub clinics: Vec<String>,
    pub specialty: Option<String>,
    pub doctor: Option<String>,
    pub date: Option<String>,
    /// `2026-12-25|t|10:30` (a time) or `2026-12-25|s|17:00` (a token session).
    pub time: Option<String>,
    /// Asked instead of a time: any | morning | afternoon | evening.
    pub period: Option<String>,
    /// A patient on this phone, or `new`.
    pub patient: Option<String>,
    pub person: Option<Person>,
    pub answers: BTreeMap<String, String>,
    /// In a chat: which screen, which question of it, its answers so far, and the page of a long list.
    pub at: usize,
    pub part: usize,
    pub form: Map<String, Value>,
    pub page: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// A screen's live content.
#[derive(Debug, Clone, Default, Serialize)]
pub struct View {
    pub intro: String,
    pub rows: Vec<Choice>,
}

/// Who goes through which steps.
pub struct Walk<'a> {
    pub db: &'a Db,
    /// Their phone, proved by a code or by WhatsApp itself.
    pub phone: String,
    pub blocks: &'a [Block],
    /// Money can be taken online here.
    pub pay: bool,
}

pub enum Done {
    Booked(Box<Appointment>, Option<Quote>),
    /// Staff give the time: the doctor, and the day asked for.
    Asked(String),
}

const OTHER: &str = "Other doctors";
const PICK: &str = "Please choose one from the list";
/// The most a drop-down shows.
const MANY: usize = 20;

fn speciality(d: &OnlineDoctor) -> String {
    d.speciality.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(OTHER).to_owned()
}

pub fn clock(t: &str) -> String {
    let (h, m) = t.split_once(':').unwrap_or((t, "00"));
    let h: u32 = h.parse().unwrap_or(0);
    format!("{}:{m} {}", if h.is_multiple_of(12) { 12 } else { h % 12 }, if h < 12 { "am" } else { "pm" })
}

pub fn day_words(date: &str) -> String {
    const W: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let d = super::patient_messages::when(date);
    let d = d.rsplit_once(' ').map(|(d, _)| d.to_owned()).unwrap_or(d);
    match weekday(date) {
        _ if date == today() => format!("Today, {d}"),
        Some(w) => format!("{} {d}", W[w.rem_euclid(7) as usize]),
        None => d,
    }
}

/// "Fri 25 Dec, 10:30 am", with the token for a token booking.
pub fn when(a: &Appointment) -> String {
    let (d, t) = a.starts_at.split_once('T').unwrap_or((&a.starts_at, ""));
    match &a.token {
        Some(k) => format!("{}, token {k}, from {}", day_words(d), clock(t)),
        None => format!("{}, {}", day_words(d), clock(t)),
    }
}

fn period_words(p: &str) -> &'static str {
    match p {
        "morning" => "Morning",
        "afternoon" => "Afternoon",
        "evening" => "Evening",
        _ => "Any time",
    }
}

struct Opening {
    id: String,
    title: String,
    start: String,
}

fn split_time(id: &str) -> Option<(&str, &str, &str)> {
    let mut p = id.split('|');
    Some((p.next()?, p.next()?, p.next()?))
}

impl Walk<'_> {
    pub async fn doctors(&self, clinic_id: &str, specialty: Option<&str>) -> Result<Vec<OnlineDoctor>> {
        Ok(bk::online_doctors(self.db).await?.into_iter().filter(|d| d.clinic_id == clinic_id && specialty.is_none_or(|s| speciality(d) == s)).collect())
    }

    async fn doctor(&self, p: &Progress) -> Result<Option<OnlineDoctor>> {
        let (Some(c), Some(d)) = (&p.clinic_id, &p.doctor) else { return Ok(None) };
        Ok(self.doctors(c, None).await?.into_iter().find(|x| &x.id == d))
    }

    fn window(&self, d: &OnlineDoctor) -> i64 {
        let ahead = rules::find(self.blocks, "date").and_then(|b| b.days_ahead).unwrap_or(30);
        ahead.min(d.booking_window_days.max(1)).clamp(1, 30)
    }

    async fn openings(&self, d: &OnlineDoctor, date: &str) -> Result<Vec<Opening>> {
        let day = bk::availability(self.db, &d.id, &d.clinic_id, date).await?;
        let mut out: Vec<Opening> =
            day.slots.iter().filter(|s| s.free).map(|s| Opening { id: format!("{date}|t|{}", s.time), title: clock(&s.time), start: s.time.clone() }).collect();
        out.extend(day.tokens.iter().filter(|t| t.open).map(|t| Opening {
            id: format!("{date}|s|{}", t.start),
            title: format!("Token, {} to {}", clock(&t.start), clock(&t.end)),
            start: t.start.clone(),
        }));
        out.sort_by(|a, b| a.start.cmp(&b.start));
        Ok(out)
    }

    /// The first free times from `from` on.
    pub async fn earliest(&self, d: &OnlineDoctor, from: Option<&str>, most: usize) -> Result<Vec<Choice>> {
        let mut out = vec![];
        for n in 0..=self.window(d) {
            let Some(date) = add_days(&today(), n) else { break };
            if from.is_some_and(|f| date.as_str() < f) {
                continue;
            }
            for o in self.openings(d, &date).await? {
                out.push(Choice {
                    title: clip(&format!("{}, {}", day_words(&date).replace("Today, ", ""), o.title), 30),
                    id: o.id,
                    description: String::new(),
                });
                if out.len() >= most {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// A screen's choices now. None: nothing to ask here (a single choice is answered by itself).
    pub async fn show(&self, p: &mut Progress, s: &Screen) -> Result<Option<View>> {
        let clinic = p.clinic_id.clone().unwrap_or_default();
        let rows = |v: Vec<Choice>| Ok(Some(View { rows: v, ..Default::default() }));
        let row = |id: &str, title: &str, description: String| Choice { id: id.into(), title: clip(title, 30), description };
        match s.kind {
            "clinic" => {
                if p.clinics.len() < 2 {
                    return Ok(None);
                }
                let all = clinics(self.db).await?;
                rows(all.iter().filter(|c| p.clinics.contains(&c.id)).map(|c| row(&c.id, &c.name, clip(c.address.as_deref().unwrap_or(""), 60))).collect())
            }
            "specialty" => {
                let mut n: BTreeMap<String, usize> = BTreeMap::new();
                for d in self.doctors(&clinic, None).await? {
                    *n.entry(speciality(&d)).or_default() += 1;
                }
                if n.len() == 1 {
                    p.specialty = n.into_keys().next();
                    return Ok(None);
                }
                rows(n.iter().map(|(k, n)| row(k, k, if *n == 1 { "1 doctor".into() } else { format!("{n} doctors") })).collect())
            }
            "doctor" => {
                let list = self.doctors(&clinic, p.specialty.as_deref()).await?;
                if let ([only], Some(true)) = (list.as_slice(), s.blocks.first().map(|b| b.skip_if_one)) {
                    p.doctor = Some(only.id.clone());
                    return Ok(None);
                }
                rows(list.iter().map(|d| row(&d.id, &d.name, d.speciality.clone().unwrap_or_default())).collect())
            }
            "date" => {
                let Some(d) = self.doctor(p).await? else { return rows(vec![]) };
                let mut v = vec![];
                for n in 0..=self.window(&d) {
                    let Some(date) = add_days(&today(), n) else { break };
                    let free = self.openings(&d, &date).await?.len();
                    if free > 0 {
                        v.push(row(&date, &day_words(&date), if free == 1 { "1 time free".into() } else { format!("{free} times free") }));
                    }
                    if v.len() >= MANY {
                        break;
                    }
                }
                Ok(Some(View { intro: format!("When would you like to see {}?", d.name), rows: v }))
            }
            "time" => {
                let Some(d) = self.doctor(p).await? else { return rows(vec![]) };
                let mode = s.blocks.first().map(|b| b.mode.as_str()).unwrap_or("choose");
                match (mode, p.date.clone()) {
                    ("request", Some(date)) => {
                        let free = self.openings(&d, &date).await?;
                        let v = ["morning", "afternoon", "evening"]
                            .into_iter()
                            .filter(|w| free.iter().any(|o| clinicflow_domain::booking::part(&o.start) == *w))
                            .chain(["any"])
                            .map(|w| row(w, period_words(w), String::new()));
                        Ok(Some(View { intro: format!("Which part of {}? We will tell you the exact time.", day_words(&date)), rows: v.collect() }))
                    }
                    ("choose", Some(date)) => {
                        let v = self.openings(&d, &date).await?.into_iter().map(|o| row(&o.id, &o.title, String::new())).collect();
                        Ok(Some(View { intro: format!("Free times on {}", day_words(&date)), rows: v }))
                    }
                    (_, from) => Ok(Some(View { intro: format!("The next free times of {}", d.name), rows: self.earliest(&d, from.as_deref(), MANY).await? })),
                }
            }
            "patient" => {
                let mine = patients::by_phone(self.db, &self.phone).await?;
                if mine.is_empty() {
                    p.patient = Some("new".into());
                    return Ok(None);
                }
                let mut v: Vec<Choice> = mine
                    .iter()
                    .take(MANY - 1)
                    .map(|m| row(&m.id, &m.name, m.age.map(|a| format!("{}, {a} years", m.mrn)).unwrap_or_else(|| m.mrn.clone())))
                    .collect();
                v.push(row("new", "Someone else", "Add a new patient".into()));
                Ok(Some(View { intro: "Who is the visit for?".into(), rows: v }))
            }
            "patient_new" => Ok((p.patient.as_deref().unwrap_or("new") == "new").then(View::default)),
            "info" => Ok(Some(View::default())),
            _ => Ok(Some(View { intro: self.summary(p).await?, ..Default::default() })),
        }
    }

    /// Check and keep a screen's answers. `Err`: what to tell the patient.
    pub async fn store(&self, p: &mut Progress, s: &Screen, data: &Value) -> Result<std::result::Result<(), String>> {
        let given = |k: &str| match &data[k] {
            Value::String(t) if !t.trim().is_empty() => Some(t.trim().to_owned()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        let pick = || Ok(Err(PICK.to_owned()));
        let clinic = p.clinic_id.clone().unwrap_or_default();
        match s.kind {
            "clinic" => match given("clinic").filter(|c| p.clinics.contains(c)) {
                Some(c) => {
                    if p.clinic_id.as_ref() != Some(&c) {
                        *p = Progress { clinic_id: Some(c), clinics: std::mem::take(&mut p.clinics), at: p.at, ..Default::default() };
                    }
                }
                None => return pick(),
            },
            "specialty" => {
                let all = self.doctors(&clinic, None).await?;
                match given("specialty").filter(|v| all.iter().any(|d| &speciality(d) == v)) {
                    Some(v) => (p.specialty, p.doctor, p.date, p.time) = (Some(v), None, None, None),
                    None => return pick(),
                }
            }
            "doctor" => {
                let list = self.doctors(&clinic, p.specialty.as_deref()).await?;
                match given("doctor").filter(|v| list.iter().any(|d| &d.id == v)) {
                    Some(v) => (p.doctor, p.date, p.time) = (Some(v), None, None),
                    None => return pick(),
                }
            }
            "date" => {
                let last = match self.doctor(p).await? {
                    Some(d) => add_days(&today(), self.window(&d)).unwrap_or_default(),
                    None => return pick(),
                };
                match given("date").filter(|v| weekday(v).is_some() && *v >= today() && *v <= last) {
                    Some(v) => (p.date, p.time, p.period) = (Some(v), None, None),
                    None => return pick(),
                }
            }
            "time" => {
                let v = given("time").unwrap_or_default();
                if s.blocks.first().is_some_and(|b| b.mode == "request") {
                    if !matches!(v.as_str(), "any" | "morning" | "afternoon" | "evening") {
                        return pick();
                    }
                    (p.period, p.time) = (Some(v), None);
                } else {
                    let fits = split_time(&v).is_some_and(|(d, k, _)| {
                        matches!(k, "t" | "s") && weekday(d).is_some() && (s.blocks[0].mode != "choose" || p.date.as_deref() == Some(d))
                    });
                    if !fits {
                        return pick();
                    }
                    (p.time, p.period) = (Some(v), None);
                }
            }
            "patient" => {
                let v = given("patient").unwrap_or_default();
                if v != "new" && !patients::by_phone(self.db, &self.phone).await?.iter().any(|m| m.id == v) {
                    return pick();
                }
                p.patient = Some(v);
            }
            "patient_new" => {
                let name = match rules::read_name(&given("name").unwrap_or_default()) {
                    Ok(n) => n,
                    Err(e) => return Ok(Err(e)),
                };
                let mut who = Person { name, ..Default::default() };
                if !s.blocks.first().is_some_and(|b| b.name_only) {
                    match rules::read_age(&given("age").unwrap_or_default()) {
                        Ok(a) => who.age = Some(a),
                        Err(e) => return Ok(Err(e)),
                    }
                    who.gender = given("gender").filter(|g| matches!(g.as_str(), "female" | "male" | "other"));
                    if who.gender.is_none() {
                        return pick();
                    }
                }
                (p.patient, p.person) = (Some("new".into()), Some(who));
            }
            "info" => {
                for b in &s.blocks {
                    match rules::read_answer(b, &data[rules::field(&b.id)]) {
                        Ok(Some(a)) => drop(p.answers.insert(b.id.clone(), a)),
                        Ok(None) => drop(p.answers.remove(&b.id)),
                        Err(e) => return Ok(Err(e)),
                    }
                }
            }
            _ => {}
        }
        Ok(Ok(()))
    }

    /// The answers in the order they were asked, as kept with the booking.
    fn answers(&self, p: &Progress) -> Vec<Answer> {
        self.blocks
            .iter()
            .filter(|b| b.kind == "question" || b.kind == "consent")
            .filter_map(|b| {
                p.answers
                    .get(&b.id)
                    .map(|a| Answer { question: if b.kind == "consent" { format!("Agreed: {}", b.text) } else { b.text.clone() }, answer: a.clone() })
            })
            .collect()
    }

    async fn summary(&self, p: &Progress) -> Result<String> {
        let d = self.doctor(p).await?;
        let who = match (p.patient.as_deref(), &p.person) {
            (Some("new") | None, Some(n)) => n.name.clone(),
            (Some(id), _) => patients::by_phone(self.db, &self.phone).await?.into_iter().find(|m| m.id == id).map(|m| m.name).unwrap_or_default(),
            _ => String::new(),
        };
        let at = match (&p.time, &p.period, &p.date) {
            (Some(t), ..) => split_time(t)
                .map(|(d, k, h)| if k == "s" { format!("{}, token, from {}", day_words(d), clock(h)) } else { format!("{}, {}", day_words(d), clock(h)) }),
            (_, Some(w), Some(d)) => Some(format!("{}, {}. We will tell you the exact time.", day_words(d), period_words(w).to_lowercase())),
            _ => None,
        };
        let mut lines = vec![format!("Patient: {who}")];
        if let Some(d) = &d {
            lines.push(format!("Doctor: {}", d.name));
            lines.push(format!("Clinic: {}", d.clinic_name));
        }
        lines.push(format!("When: {}", at.unwrap_or_default()));
        for a in self.answers(p).iter().filter(|a| !a.question.starts_with("Agreed: ")) {
            lines.push(format!("{} {}", clip(&a.question, 60), clip(&a.answer, 80)));
        }
        if let (Some(d), true) = (&d, self.pay)
            && let Some(q) = quote(self.db, self.blocks, d).await?
        {
            lines.push(if q.required {
                format!("To pay: {}, within {} minutes. The time is kept for you until then.", Paise(q.amount), q.hold_minutes)
            } else {
                format!("You can pay {} online after booking.", Paise(q.amount))
            });
        }
        Ok(lines.join("\n"))
    }

    /// Book it, or ask staff for a time. `key`: the same key twice books once.
    pub async fn finish(&self, p: &Progress, source: &str, conversation: Option<&str>, key: &str) -> Result<Done> {
        let d = self.doctor(p).await?.ok_or_else(|| StoreError::Invalid("Please choose a doctor".into()))?;
        let known = p.patient.clone().filter(|x| x != "new");
        let who = if known.is_some() { Person::default() } else { p.person.clone().unwrap_or_default() };
        let mut o = OnlineBook {
            practitioner_id: d.id.clone(),
            clinic_id: d.clinic_id.clone(),
            patient_id: known,
            name: Some(who.name),
            age: who.age,
            gender: who.gender,
            idempotency_key: Some(key.to_owned()),
            ..Default::default()
        };
        let mut how = How { source, conversation, answers: self.answers(p), quote: None };
        if let (Some(period), Some(date)) = (&p.period, &p.date) {
            o.date = date.clone();
            bk::ask_online(self.db, &self.phone, &o, period, how).await?;
            return Ok(Done::Asked(format!("{} on {}, {}", d.name, day_words(date), period_words(period).to_lowercase())));
        }
        let (date, kind, start) = p.time.as_deref().and_then(split_time).ok_or_else(|| StoreError::Invalid("Please choose a time".into()))?;
        o.date = date.to_owned();
        if kind == "s" {
            o.session = Some(start.to_owned())
        } else {
            o.time = Some(start.to_owned())
        }
        if self.pay {
            how.quote = quote(self.db, self.blocks, &d).await?;
        }
        let q = how.quote.clone();
        let a = bk::book_online_as(self.db, &self.phone, &o, how).await?;
        Ok(Done::Booked(Box::new(a), q))
    }
}

/// What the patient reads once it is booked, besides the time.
pub async fn after(db: &Db, c: &Confirmation, clinic_id: &str) -> Result<Vec<String>> {
    let mut out = vec![];
    if c.clinic_details
        && let Some(k) = clinics(db).await?.into_iter().find(|k| k.id == clinic_id)
    {
        out.extend(
            [k.address.map(|a| format!("{}, {a}", k.name)), k.phone.map(|p| format!("Phone {p}")), k.map_url]
                .into_iter()
                .flatten()
                .filter(|s| !s.trim().is_empty()),
        );
    }
    if !c.note.trim().is_empty() {
        out.push(c.note.trim().to_owned());
    }
    Ok(out)
}

// ---------------------------------------------------------------- the same on WhatsApp

/// A patient going through the steps in a chat or in the form.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Going {
    pub id: String,
    pub conversation_id: String,
    /// form | chat
    pub way: String,
    pub booking_form_version_id: Option<String>,
    answers: String,
    /// open | done | over
    pub status: String,
    pub appointment_id: Option<String>,
    pub told_at: Option<i64>,
    pub expires_at: i64,
}

impl Going {
    pub fn progress(&self) -> Progress {
        serde_json::from_str(&self.answers).unwrap_or_default()
    }

    pub fn live(&self) -> bool {
        self.status == "open" && self.expires_at > now_ms()
    }
}

const GOING: &str = "SELECT id, conversation_id, way, booking_form_version_id, answers, status, appointment_id, told_at, expires_at FROM booking_progress";
const A_DAY: i64 = 24 * 3_600_000;

pub async fn going(db: &Db, id: &str) -> Result<Option<Going>> {
    Ok(sqlx::query_as(&db.sql(&format!("{GOING} WHERE id = ?"))).bind(id).fetch_optional(db.pool()).await?)
}

/// The steps being asked in this chat now.
pub async fn going_in(db: &Db, conversation_id: &str) -> Result<Option<Going>> {
    let q = db.sql(&format!("{GOING} WHERE conversation_id = ? AND way = 'chat' AND status = 'open' AND expires_at > ? ORDER BY created_at DESC LIMIT 1"));
    Ok(sqlx::query_as(&q).bind(conversation_id).bind(now_ms()).fetch_optional(db.pool()).await?)
}

/// Start; whatever was open in this chat before is over.
pub async fn go(db: &Db, conversation_id: &str, way: &str, version_id: Option<&str>, p: &Progress) -> Result<Going> {
    stop(db, conversation_id).await?;
    let id = new_id();
    let now = now_ms();
    let q = db.sql(
        "INSERT INTO booking_progress (id, conversation_id, way, booking_form_version_id, answers, status, created_at, expires_at) VALUES (?, ?, ?, ?, ?, 'open', ?, ?)",
    );
    sqlx::query(&q)
        .bind(&id)
        .bind(conversation_id)
        .bind(way)
        .bind(version_id)
        .bind(json!(p).to_string())
        .bind(now)
        .bind(now + A_DAY)
        .execute(db.pool())
        .await?;
    going(db, &id).await?.ok_or(StoreError::NotFound)
}

pub async fn stop(db: &Db, conversation_id: &str) -> Result<()> {
    let q = db.sql("UPDATE booking_progress SET status = 'over' WHERE conversation_id = ? AND way = 'chat' AND status = 'open'");
    sqlx::query(&q).bind(conversation_id).execute(db.pool()).await?;
    Ok(())
}

pub async fn keep(db: &Db, id: &str, version_id: Option<&str>, p: &Progress) -> Result<()> {
    let q = db.sql("UPDATE booking_progress SET answers = ?, booking_form_version_id = ? WHERE id = ? AND status = 'open'");
    sqlx::query(&q).bind(json!(p).to_string()).bind(version_id).bind(id).execute(db.pool()).await?;
    Ok(())
}

pub async fn done(db: &Db, id: &str, appointment_id: Option<&str>) -> Result<()> {
    let q = db.sql("UPDATE booking_progress SET status = 'done', appointment_id = ? WHERE id = ?");
    sqlx::query(&q).bind(appointment_id).bind(id).execute(db.pool()).await?;
    Ok(())
}

/// May the patient be told how it went? True once.
pub async fn tell_once(db: &Db, id: &str) -> Result<bool> {
    let q = db.sql("UPDATE booking_progress SET told_at = ? WHERE id = ? AND told_at IS NULL");
    Ok(sqlx::query(&q).bind(now_ms()).bind(id).execute(db.pool()).await?.rows_affected() > 0)
}

/// A published version as a form at Meta, on one number.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Flow {
    pub id: String,
    pub whatsapp_phone_number_id: String,
    pub booking_form_version_id: String,
    pub meta_flow_id: Option<String>,
    /// pending | published | failed | old
    pub status: String,
    pub last_error: Option<String>,
}

pub async fn flows(db: &Db, number_id: &str) -> Result<Vec<Flow>> {
    let q = db.sql(
        "SELECT id, whatsapp_phone_number_id, booking_form_version_id, meta_flow_id, status, last_error FROM whatsapp_flows WHERE whatsapp_phone_number_id = ? ORDER BY created_at DESC",
    );
    Ok(sqlx::query_as(&q).bind(number_id).fetch_all(db.pool()).await?)
}

pub async fn flow(db: &Db, number_id: &str, version_id: &str) -> Result<Option<Flow>> {
    Ok(flows(db, number_id).await?.into_iter().find(|f| f.booking_form_version_id == version_id))
}

pub async fn set_flow(db: &Db, number_id: &str, version_id: &str, status: &str, meta_id: Option<&str>, error: Option<&str>) -> Result<()> {
    let q = db.sql(
        "INSERT INTO whatsapp_flows (id, whatsapp_phone_number_id, booking_form_version_id, meta_flow_id, status, last_error, created_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (whatsapp_phone_number_id, booking_form_version_id) DO UPDATE SET status = excluded.status, last_error = excluded.last_error, \
         meta_flow_id = COALESCE(excluded.meta_flow_id, whatsapp_flows.meta_flow_id)",
    );
    sqlx::query(&q).bind(new_id()).bind(number_id).bind(version_id).bind(meta_id).bind(status).bind(error).bind(now_ms()).execute(db.pool()).await?;
    Ok(())
}

/// Ask for a version to be made a form on a number (the worker does it). A form that is there or on its way is left.
pub async fn want_flow(db: &Db, number_id: &str, version_id: &str, again: bool) -> Result<()> {
    if let Some(f) = flow(db, number_id, version_id).await?
        && !(again && f.status == "failed")
    {
        return Ok(());
    }
    set_flow(db, number_id, version_id, "pending", None, None).await?;
    let mut tx = db.begin().await?;
    let key = format!("whatsapp.flow:{number_id}:{version_id}:{}", if again { new_id() } else { String::new() });
    outbox::enqueue(&mut tx, "whatsapp.flow_publish", &key, &json!({"number_id": number_id, "version_id": version_id})).await?;
    tx.commit().await
}
