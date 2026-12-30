//! Patient portal (today's spec §106; mock-up patient-portal.html, port step 8c): sign in with a phone code, then see
//! the records of the people registered with that number. The phone is checked again on every request, so a number
//! changed at the desk loses access at once. Only given reports are shown, and opening one is written to "Who opened".

use super::bookings::{self, Appointment};
use super::{feedback, lab, patient_record, patients, queue, radiology, reminders};
use crate::{Db, Result, StoreError, now_ms, today};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// A session lasts this long after it was last used.
const SESSION_MS: i64 = 60 * 86_400_000;

/// Portal codes are their own kind: a code from online booking or a kiosk never opens records.
fn portal_code(code: &str) -> String {
    format!("portal:{}", code.trim())
}

pub async fn code_send(db: &Db, phone: &str, code: &str) -> Result<()> {
    bookings::otp_send(db, phone, &portal_code(code)).await
}

fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Check the code and open a session for `token` (made by the caller).
pub async fn sign_in(db: &Db, phone: &str, code: &str, token: &str) -> Result<String> {
    let phone = bookings::otp_verify(db, phone, &portal_code(code)).await?;
    let now = now_ms();
    sqlx::query(&db.sql("DELETE FROM portal_sessions WHERE expires_at < ?")).bind(now).execute(db.pool()).await?;
    sqlx::query(&db.sql("INSERT INTO portal_sessions (id, token_hash, phone, created_at, expires_at) VALUES (?, ?, ?, ?, ?)"))
        .bind(clinicflow_domain::new_id())
        .bind(hash(token))
        .bind(&phone)
        .bind(now)
        .bind(now + SESSION_MS)
        .execute(db.pool())
        .await?;
    Ok(phone)
}

/// The phone a session belongs to; using it keeps it open.
pub async fn phone_of(db: &Db, token: &str) -> Result<String> {
    let now = now_ms();
    let q = db.sql("UPDATE portal_sessions SET expires_at = ? WHERE token_hash = ? AND expires_at > ? RETURNING phone");
    let phone: Option<String> = sqlx::query_scalar(&q).bind(now + SESSION_MS).bind(hash(token)).bind(now).fetch_optional(db.pool()).await?;
    phone.ok_or(StoreError::NotFound)
}

/// Sign out this device, or every device signed in with the same number.
pub async fn sign_out(db: &Db, token: &str, everywhere: bool) -> Result<()> {
    let sql = if everywhere {
        "DELETE FROM portal_sessions WHERE phone IN (SELECT phone FROM portal_sessions WHERE token_hash = ?)"
    } else {
        "DELETE FROM portal_sessions WHERE token_hash = ?"
    };
    sqlx::query(&db.sql(sql)).bind(hash(token)).execute(db.pool()).await?;
    // Their phones get no more notifications.
    sqlx::query("DELETE FROM portal_push WHERE session_id NOT IN (SELECT id FROM portal_sessions)").execute(db.pool()).await?;
    Ok(())
}

/// A phone that asked for notifications (web push), as its browser gave it.
#[derive(Debug, Clone, Deserialize, sqlx::FromRow)]
pub struct Phone {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    #[serde(skip)]
    pub link: String,
}

/// Send this sign-in's messages to a phone; `link` is the page a tap opens.
pub async fn push_on(db: &Db, token: &str, p: &Phone, link: &str) -> Result<()> {
    let session: Option<String> = sqlx::query_scalar(&db.sql("SELECT id FROM portal_sessions WHERE token_hash = ? AND expires_at > ?"))
        .bind(hash(token))
        .bind(now_ms())
        .fetch_optional(db.pool())
        .await?;
    sqlx::query(&db.sql(
        "INSERT INTO portal_push (id, session_id, endpoint, p256dh, auth, link, created_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (endpoint) DO UPDATE SET session_id = excluded.session_id, p256dh = excluded.p256dh, auth = excluded.auth, link = excluded.link",
    ))
    .bind(clinicflow_domain::new_id())
    .bind(session.ok_or(StoreError::NotFound)?)
    .bind(&p.endpoint)
    .bind(&p.p256dh)
    .bind(&p.auth)
    .bind(link)
    .bind(now_ms())
    .execute(db.pool())
    .await?;
    Ok(())
}

/// Stop notifications on the phones of this sign-in.
pub async fn push_off(db: &Db, token: &str) -> Result<()> {
    let q = db.sql("DELETE FROM portal_push WHERE session_id IN (SELECT id FROM portal_sessions WHERE token_hash = ?)");
    sqlx::query(&q).bind(hash(token)).execute(db.pool()).await?;
    Ok(())
}

/// Phones to tell about something for the patients of this number: signed in now, with the number they have now.
pub async fn phones_of(db: &Db, phone: &str) -> Result<Vec<Phone>> {
    let q = db.sql(
        "SELECT p.endpoint, p.p256dh, p.auth, p.link FROM portal_push p JOIN portal_sessions s ON s.id = p.session_id WHERE s.phone = ? AND s.expires_at > ?",
    );
    Ok(sqlx::query_as(&q).bind(patients::normalize_phone(phone)).bind(now_ms()).fetch_all(db.pool()).await?)
}

/// The browser gave this phone's address up.
pub async fn push_gone(db: &Db, endpoint: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM portal_push WHERE endpoint = ?")).bind(endpoint).execute(db.pool()).await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub mrn: String,
}

/// The people registered with this number. A number that is only someone's contact person does not open their records.
pub async fn people(db: &Db, phone: &str) -> Result<Vec<Person>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as(&db.sql("SELECT id, full_name, mrn FROM patients WHERE phone_e164 = ? AND status = 'active' AND deleted_at IS NULL ORDER BY mrn"))
            .bind(patients::normalize_phone(phone))
            .fetch_all(db.pool())
            .await?;
    Ok(rows.into_iter().map(|(id, name, mrn)| Person { id, name: patients::shown_name(&name), mrn }).collect())
}

/// At most this many people on one number, so nobody fills the clinic's list from a phone.
const FAMILY_MOST: usize = 10;

#[derive(Debug, Clone, Deserialize)]
pub struct NewPerson {
    pub name: String,
    pub gender: String,
    /// `YYYY-MM-DD`, or the age in years.
    #[serde(default)]
    pub birth_date: Option<String>,
    #[serde(default)]
    pub age: Option<i64>,
}

/// Someone in the family adds another person on their own number (today's "add patient"). The same name again opens the
/// record that is there. Only for a number the clinic already knows.
pub async fn add_person(db: &Db, phone: &str, n: &NewPerson) -> Result<String> {
    let name = n.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 120 {
        return Err(StoreError::Invalid("Write the full name".into()));
    }
    if !["male", "female", "other"].contains(&n.gender.as_str()) {
        return Err(StoreError::Invalid("Choose male, female or other".into()));
    }
    let born = n.birth_date.as_deref().map(str::trim).filter(|b| !b.is_empty());
    let known = match (born, n.age) {
        (Some(b), _) => patients::age_on(b, &today()).is_some_and(|a| a <= 130),
        (None, Some(a)) => (0..=130).contains(&a),
        (None, None) => false,
    };
    if !known {
        return Err(StoreError::Invalid("Give the date of birth, or the age in years".into()));
    }
    let family = people(db, phone).await?;
    let Some(first) = family.first() else {
        return Err(StoreError::Conflict("Ask the clinic to register you first".into()));
    };
    if let Some(p) = family.iter().find(|p| p.name.to_lowercase() == name.to_lowercase()) {
        return Ok(p.id.clone());
    }
    if family.len() >= FAMILY_MOST {
        return Err(StoreError::Conflict("This number has many people already. Ask the clinic to add more.".into()));
    }
    let q = db.sql("SELECT registered_clinic_id FROM patients WHERE id = ?");
    let mut clinic: Option<String> = sqlx::query_scalar(&q).bind(&first.id).fetch_one(db.pool()).await?;
    if clinic.is_none() {
        clinic = sqlx::query_scalar("SELECT id FROM clinics WHERE deleted_at IS NULL ORDER BY id LIMIT 1").fetch_optional(db.pool()).await?;
    }
    let new = patients::NewPatient {
        name,
        phone: Some(phone.to_owned()),
        gender: Some(n.gender.clone()),
        birth_date: born.map(str::to_owned),
        age: n.age,
        ..Default::default()
    };
    let mut tx = db.begin().await?;
    let made = patients::create(&mut tx, &new, clinic.as_deref(), None).await?;
    patient_record::log_in(&mut tx, &made.id, None, "portal", Some("Added by the family on the portal")).await?;
    tx.commit().await?;
    Ok(made.id)
}

/// This patient, if the phone may see them.
pub async fn allowed(db: &Db, phone: &str, patient_id: &str) -> Result<()> {
    if people(db, phone).await?.iter().any(|p| p.id == patient_id) { Ok(()) } else { Err(StoreError::NotFound) }
}

#[derive(Debug, Clone, Serialize)]
pub struct Upcoming {
    pub id: String,
    pub starts_at: String,
    pub token: Option<String>,
    pub doctor_name: String,
    pub clinic_name: String,
    pub can_cancel: bool,
    /// It is today: "I am at the clinic".
    pub can_check_in: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TokenToday {
    pub token: String,
    pub doctor_name: String,
    pub room: Option<String>,
    pub called: bool,
    pub ahead: i64,
    pub wait_minutes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Medicine {
    pub name: String,
    pub frequency: Option<String>,
    pub timing: Option<String>,
    pub days: Option<i64>,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Visit {
    pub id: String,
    pub day: String,
    pub doctor: Option<String>,
    pub clinic: Option<String>,
    pub medicines: Vec<Medicine>,
    /// The visit is over: its prescription can be opened as a PDF.
    pub paper: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportRow {
    /// lab | scan
    pub kind: &'static str,
    /// The lab order or the scan.
    pub id: String,
    pub day: String,
    pub title: String,
}

/// A paper staff chose to show this patient.
#[derive(Debug, Clone, Serialize)]
pub struct DocumentRow {
    pub id: String,
    pub title: String,
    pub day: String,
    pub pdf: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub upcoming: Vec<Upcoming>,
    /// The last visit, to be rated.
    pub rate: Option<feedback::ToRate>,
    pub tokens: Vec<TokenToday>,
    /// Checked in today, but the clinic takes payment before the token.
    pub pay_at_desk: bool,
    pub documents: Vec<DocumentRow>,
    pub visits: Vec<Visit>,
    pub reports: Vec<ReportRow>,
    pub bills: Vec<patient_record::Bill>,
    pub due: i64,
}

/// Bookings can be cancelled from the portal up to an hour before.
fn can_cancel(a: &Appointment) -> bool {
    a.starts_at > reminders::local(now_ms() + 3_600_000)
}

pub async fn overview(db: &Db, phone: &str, patient_id: &str) -> Result<Overview> {
    allowed(db, phone, patient_id).await?;
    let upcoming = bookings::upcoming_of(db, patient_id)
        .await?
        .into_iter()
        .map(|a| Upcoming {
            can_cancel: can_cancel(&a),
            can_check_in: a.starts_at.get(..10) == Some(today().as_str()),
            id: a.id,
            starts_at: a.starts_at,
            token: a.token,
            doctor_name: a.doctor_name,
            clinic_name: a.clinic_name,
        })
        .collect();
    let today_tokens: Vec<(String, String, String, String)> = sqlx::query_as(&db.sql(
        "SELECT e.id, t.status, t.token_no, e.status FROM queue_tokens t JOIN encounters e ON e.id = t.encounter_id WHERE e.patient_id = ? AND e.visit_date = ? \
         AND t.status IN ('waiting', 'called', 'acknowledged') AND t.deleted_at IS NULL AND e.deleted_at IS NULL",
    ))
    .bind(patient_id)
    .bind(today())
    .fetch_all(db.pool())
    .await?;
    let mut tokens = vec![];
    let pay_at_desk = today_tokens.iter().any(|t| t.3 == "planned");
    for (encounter, status, token, _) in today_tokens.into_iter().filter(|t| t.3 != "planned") {
        let p = queue::place_of(db, &encounter).await?;
        tokens.push(TokenToday { token, doctor_name: p.doctor_name, room: p.room, called: status != "waiting", ahead: p.ahead, wait_minutes: p.wait_minutes });
    }
    type Item = (String, String, Option<String>, Option<String>, Option<String>, Option<i64>, Option<String>);
    let items: Vec<Item> = sqlx::query_as(&db.sql(
        "SELECT r.encounter_id, i.medicine_name, i.strength, i.frequency, i.timing, i.duration_days, i.instructions FROM prescription_items i \
         JOIN prescriptions r ON r.id = i.prescription_id WHERE r.patient_id = ? AND r.issued_at IS NOT NULL AND r.status <> 'cancelled' \
         AND r.deleted_at IS NULL AND i.deleted_at IS NULL ORDER BY i.sort",
    ))
    .bind(patient_id)
    .fetch_all(db.pool())
    .await?;
    let mut medicines: HashMap<String, Vec<Medicine>> = HashMap::new();
    for (encounter, name, strength, frequency, timing, days, instructions) in items {
        let name = match strength.filter(|s| !s.is_empty() && !name.contains(s.as_str())) {
            Some(s) => format!("{name} {s}"),
            None => name,
        };
        medicines.entry(encounter).or_default().push(Medicine { name, frequency, timing, days, instructions });
    }
    let visits = patient_record::visits(db, patient_id)
        .await?
        .into_iter()
        .filter(|v| v.status != "cancelled")
        .map(|v| Visit {
            paper: v.status == "finished",
            medicines: medicines.remove(&v.id).unwrap_or_default(),
            id: v.id,
            day: v.visit_date,
            doctor: v.doctor,
            clinic: v.clinic,
        })
        .collect();
    let mut reports: Vec<ReportRow> = lab::of_patient(db, patient_id, 100)
        .await?
        .into_iter()
        .filter(|l| l.report_id.is_some())
        .map(|l| ReportRow { kind: "lab", id: l.order_id, day: l.day, title: l.tests })
        .collect();
    reports.extend(radiology::of_patient(db, patient_id, 100).await?.into_iter().filter(|s| s.impression.is_some()).map(|s| ReportRow {
        kind: "scan",
        id: s.exam_id,
        day: s.day,
        title: s.scan,
    }));
    reports.sort_by(|a, b| b.day.cmp(&a.day));
    let bills: Vec<_> = patient_record::bills(db, patient_id).await?.into_iter().filter(|b| b.status != "void").collect();
    let due = bills.iter().map(|b| b.balance.max(0)).sum();
    let documents = patient_record::portal_documents(db, patient_id)
        .await?
        .into_iter()
        .map(|d| DocumentRow {
            day: d.document_date.unwrap_or_else(|| reminders::local(d.created_at)[..10].to_owned()),
            pdf: d.mime == "application/pdf",
            id: d.id,
            title: d.title,
        })
        .collect();
    Ok(Overview { pay_at_desk, documents, rate: feedback::to_rate(db, patient_id).await?, upcoming, tokens, visits, reports, bills, due })
}

#[derive(Debug, Clone, Serialize)]
pub struct ResultRow {
    pub name: String,
    pub value: String,
    pub range: String,
    /// "High", "Low"… empty when normal.
    pub flag: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Opened {
    pub title: String,
    pub patient: String,
    pub mrn: String,
    pub doctor: Option<String>,
    pub given_at: i64,
    pub corrected: bool,
    pub rows: Vec<ResultRow>,
    /// Scans: findings, impression and advice; lab: the conclusion.
    pub texts: Vec<(String, String)>,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Open the newest given report of a lab order or a scan.
pub async fn report(db: &Db, phone: &str, patient_id: &str, kind: &str, id: &str) -> Result<Opened> {
    allowed(db, phone, patient_id).await?;
    opened(db, patient_id, kind, id, "on the portal").await
}

/// The report itself, for someone already let in; `how` says in "Who opened" how they got here.
pub(super) async fn opened(db: &Db, patient_id: &str, kind: &str, id: &str, how: &str) -> Result<Opened> {
    let sql = match kind {
        "lab" => {
            "SELECT r.snapshot, r.status, r.released_at FROM lab_reports r JOIN lab_orders o ON o.id = r.lab_order_id WHERE o.id = ? AND o.patient_id = ? \
             AND r.status IN ('final', 'amended') AND r.deleted_at IS NULL ORDER BY r.report_version DESC LIMIT 1"
        }
        "scan" => {
            "SELECT r.snapshot, r.status, r.signed_at FROM scan_reports r JOIN scan_exams e ON e.id = r.scan_exam_id JOIN scan_orders o ON o.id = e.scan_order_id \
             WHERE e.id = ? AND o.patient_id = ? AND r.status IN ('final', 'amended') AND r.deleted_at IS NULL ORDER BY r.report_version DESC LIMIT 1"
        }
        _ => return Err(StoreError::NotFound),
    };
    let row: Option<(Option<String>, String, Option<i64>)> = sqlx::query_as(&db.sql(sql)).bind(id).bind(patient_id).fetch_optional(db.pool()).await?;
    let (snapshot, status, at) = row.ok_or(StoreError::NotFound)?;
    let v: Value = serde_json::from_str(&snapshot.unwrap_or_default()).unwrap_or_else(|_| json!({}));
    let mut texts = vec![];
    for (key, label) in [("findings", "Findings"), ("impression", "Impression"), ("conclusion", "Conclusion"), ("advice", "Advice")] {
        if let Some(t) = text(&v[key]) {
            texts.push((label.to_owned(), t));
        }
    }
    let rows = v["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let value = text(&r["value"])?;
            Some(ResultRow {
                name: text(&r["name"]).unwrap_or_default(),
                value: format!("{value} {}", text(&r["unit"]).unwrap_or_default()).trim().to_owned(),
                range: text(&r["range"]).unwrap_or_default(),
                flag: text(&r["flag"]).and(text(&r["flag_label"])).unwrap_or_default(),
            })
        })
        .collect();
    let title = text(&v["scan"]).unwrap_or_else(|| "Lab report".into());
    patient_record::log_access(db, patient_id, None, "portal", Some(&format!("{title} opened by the patient {how}"))).await?;
    Ok(Opened {
        title,
        patient: text(&v["patient"]).unwrap_or_default(),
        mrn: text(&v["mrn"]).unwrap_or_default(),
        doctor: text(&v["doctor"]),
        given_at: at.unwrap_or(0),
        corrected: status == "amended",
        rows,
        texts,
    })
}

/// "I am at the clinic": the patient checks in today's booking. Their token, or None when they pay at the desk first.
pub async fn check_in(db: &Db, phone: &str, id: &str) -> Result<Option<queue::Place>> {
    let a = bookings::get(db, id).await?;
    allowed(db, phone, &a.patient_id).await?;
    if !matches!(a.status.as_str(), "booked" | "confirmed") {
        return Err(StoreError::Conflict("This booking is already checked in or closed.".into()));
    }
    let (_, e) = bookings::check_in(db, id, None).await?;
    if e.status == "planned" { Ok(None) } else { Ok(Some(queue::place_of(db, &e.id).await?)) }
}

/// The patient cancels a booking, up to an hour before.
pub async fn cancel(db: &Db, phone: &str, id: &str) -> Result<()> {
    let a = bookings::get(db, id).await?;
    allowed(db, phone, &a.patient_id).await?;
    if !can_cancel(&a) {
        return Err(StoreError::Conflict("It is too late to cancel here. Please call the clinic.".into()));
    }
    bookings::cancel(db, id, "Patient cancelled on the portal", None).await?;
    Ok(())
}
