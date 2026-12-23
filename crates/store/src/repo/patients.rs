//! Patient master (today's `patients`, `patient_identifiers`, `patient_clinics`; FHIR Patient).
//! The MRN comes from the organization-wide `mrn` series; phone is optional and not unique.

use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::numbering;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    mrn: String,
    given_name: Option<String>,
    family_name: Option<String>,
    full_name: String,
    gender: Option<String>,
    birth_date: Option<String>,
    phone_e164: Option<String>,
    flags: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Patient {
    pub id: String,
    pub mrn: String,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    /// `full_name`, the name staff see.
    pub name: String,
    /// FHIR: male | female | other | unknown.
    pub gender: Option<String>,
    pub birth_date: Option<String>,
    /// Whole years on today's date, from `birth_date`.
    pub age: Option<i64>,
    /// E.164, e.g. `+919800000001`.
    pub phone: Option<String>,
    /// JSON array: `["Diabetic"]`
    pub flags: String,
}

impl From<Row> for Patient {
    fn from(r: Row) -> Self {
        let age = r.birth_date.as_deref().and_then(|b| age_on(b, &today()));
        Patient {
            id: r.id,
            mrn: r.mrn,
            given_name: r.given_name,
            family_name: r.family_name,
            name: shown_name(&r.full_name),
            gender: r.gender,
            birth_date: r.birth_date,
            age,
            phone: r.phone_e164,
            flags: r.flags,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewPatient {
    /// Full name as typed at the desk; used when given/family are not sent separately.
    #[serde(default)]
    pub name: String,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub phone: Option<String>,
    /// `YYYY-MM-DD`; or `age` in years, which stores an estimated birth date.
    pub birth_date: Option<String>,
    pub age: Option<i64>,
    /// M / F / male / female / other.
    #[serde(alias = "sex")]
    pub gender: Option<String>,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// Address parts, kept as JSON like today's app.
    #[serde(default)]
    pub line1: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub district: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    /// en | ml | ar | hi | ta
    #[serde(default)]
    pub preferred_language: Option<String>,
    /// The file number in the old system (found by search as "Old file no.").
    #[serde(default)]
    pub file_no: Option<String>,
    /// No name known: saved as "Unknown Patient"; the name can be added later.
    #[serde(default)]
    pub unknown: bool,
}

/// The address JSON from its parts (`None` when all are empty).
pub fn address_json(line1: &Option<String>, city: &Option<String>, district: &Option<String>, postal_code: &Option<String>) -> Option<String> {
    let t = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let a = json!({"line1": t(line1), "city": t(city), "district": t(district), "postal_code": t(postal_code)});
    a.as_object().is_some_and(|o| o.values().any(|v| !v.is_null())).then(|| a.to_string())
}

/// Preferred languages offered at registration.
pub const LANGUAGES: [&str; 5] = ["en", "ml", "ar", "hi", "ta"];

/// The name staff see.
pub fn shown_name(full: &str) -> String {
    if full.trim().is_empty() { "Unknown Patient".into() } else { full.to_owned() }
}

const COLS: &str = "id, mrn, given_name, family_name, full_name, gender, birth_date, phone_e164, flags";

/// E.164 for India by default: `98000 00001` → `+919800000001`. WhatsApp's `wa_id` (`919800000001`) also works.
pub fn normalize_phone(p: &str) -> String {
    let d: String = p.chars().filter(char::is_ascii_digit).collect();
    match d.len() {
        0 => String::new(),
        10 => format!("+91{d}"),
        11 if d.starts_with('0') => format!("+91{}", &d[1..]),
        _ => format!("+{d}"),
    }
}

/// FHIR gender from what the desk typed.
pub fn gender(g: &str) -> Option<&'static str> {
    match g.trim().to_lowercase().as_str() {
        "m" | "male" => Some("male"),
        "f" | "female" => Some("female"),
        "o" | "other" => Some("other"),
        "u" | "unknown" => Some("unknown"),
        _ => None,
    }
}

/// Whole years between `birth` and `on`, both `YYYY-MM-DD`.
pub fn age_on(birth: &str, on: &str) -> Option<i64> {
    let p = |s: &str| -> Option<(i64, i64, i64)> { Some((s.get(..4)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(8..10)?.parse().ok()?)) };
    let (by, bm, bd) = p(birth)?;
    let (y, m, d) = p(on)?;
    let mut a = y - by;
    if (m, d) < (bm, bd) {
        a -= 1;
    }
    (a >= 0).then_some(a)
}

pub async fn create(tx: &mut Tx, p: &NewPatient, clinic_id: Option<&str>, user_id: Option<&str>) -> Result<Patient> {
    let trim = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (given, family) = match (trim(&p.given_name), trim(&p.family_name)) {
        (None, None) => (Some(p.name.trim().to_owned()).filter(|s| !s.is_empty()), None),
        gf => gf,
    };
    let full = [given.as_deref(), family.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    if full.is_empty() && !p.unknown {
        return Err(StoreError::Invalid("Fill in the name, or choose Unknown patient".into()));
    }
    let name_status = if full.is_empty() { "unknown" } else { "known" };
    let email = trim(&p.email);
    if email.as_deref().is_some_and(|e| !e.contains('@')) {
        return Err(StoreError::Invalid("Email is not valid".into()));
    }
    let address = address_json(&p.line1, &p.city, &p.district, &p.postal_code);
    let language = p.preferred_language.as_deref().filter(|l| LANGUAGES.contains(l)).unwrap_or("en");
    let (birth_date, estimated) = match (&p.birth_date, p.age) {
        (Some(b), _) if age_on(b, &today()).is_some() => (Some(b.clone()), false),
        (_, Some(a)) if (0..=130).contains(&a) => {
            let t = today();
            (Some(format!("{:04}{}", t[..4].parse::<i64>().unwrap_or(2000) - a, &t[4..])), true)
        }
        _ => (None, false),
    };
    let gender = p.gender.as_deref().and_then(gender);
    let id = clinicflow_domain::new_id();
    let mrn = tx.issue_number(numbering::MRN, clinic_id.unwrap_or("")).await?;
    let raw_phone = trim(&p.phone);
    let phone = raw_phone.as_deref().map(normalize_phone).filter(|s| !s.is_empty());
    let flags = serde_json::to_string(&p.flags).unwrap_or_else(|_| "[]".into());
    let q = tx.sql(
        "INSERT INTO patients (id, mrn, given_name, family_name, full_name, name_status, gender, birth_date, birth_date_estimated, phone, phone_e164, email, address, preferred_language, flags, status, registered_clinic_id, created_by, created_at, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?, ?, ?, 1, ?, ?)",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(&mrn)
        .bind(&given)
        .bind(&family)
        .bind(&full)
        .bind(name_status)
        .bind(gender)
        .bind(&birth_date)
        .bind(super::flag(estimated))
        .bind(&raw_phone)
        .bind(&phone)
        .bind(&email)
        .bind(&address)
        .bind(language)
        .bind(&flags)
        .bind(clinic_id)
        .bind(user_id)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log(
        "patients",
        &id,
        "insert",
        &json!({"mrn": mrn, "full_name": full, "gender": gender, "birth_date": birth_date, "phone_e164": phone, "flags": p.flags}),
    )
    .await?;
    let iid = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO patient_identifiers (id, patient_id, system, value, is_primary, version, updated_at, updated_by_device) VALUES (?, ?, 'mrn', ?, 1, 1, ?, ?)",
    ))
    .bind(&iid)
    .bind(&id)
    .bind(&mrn)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await?;
    tx.log("patient_identifiers", &iid, "insert", &json!({"patient_id": id, "system": "mrn", "value": mrn})).await?;
    if let Some(f) = trim(&p.file_no) {
        add_identifier(tx, &id, "local_legacy", &f).await?;
    }
    if let Some(c) = clinic_id {
        link_clinic(tx, &id, c).await?;
    }
    let row = Row { id, mrn, given_name: given, family_name: family, full_name: full, gender: gender.map(String::from), birth_date, phone_e164: phone, flags };
    Ok(row.into())
}

/// Another number for the patient (old file no., ABHA…). A number already used by someone else is refused.
pub async fn add_identifier(tx: &mut Tx, patient_id: &str, system: &str, value: &str) -> Result<()> {
    let iid = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql(
        "INSERT INTO patient_identifiers (id, patient_id, system, value, is_primary, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 0, 1, ?, ?)",
    ))
    .bind(&iid)
    .bind(patient_id)
    .bind(system)
    .bind(value)
    .bind(hlc)
    .bind(dev)
    .execute(&mut *tx.tx)
    .await
    .map_err(|e| {
        let e = StoreError::from(e);
        if e.is_unique_violation() { StoreError::Conflict(format!("{value} is already used by another patient")) } else { e }
    })?;
    tx.log("patient_identifiers", &iid, "insert", &json!({"patient_id": patient_id, "system": system, "value": value})).await
}

/// Record that the patient visits this clinic (first and last visit).
pub async fn link_clinic(tx: &mut Tx, patient_id: &str, clinic_id: &str) -> Result<()> {
    let now = now_ms();
    let (hlc, dev) = (tx.hlc(), tx.device());
    let q = tx.sql(
        "INSERT INTO patient_clinics (id, patient_id, clinic_id, first_visit_at, last_visit_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 1, ?, ?) \
         ON CONFLICT (patient_id, clinic_id) DO UPDATE SET last_visit_at = excluded.last_visit_at, version = patient_clinics.version + 1, updated_at = excluded.updated_at, updated_by_device = excluded.updated_by_device",
    );
    let id = clinicflow_domain::new_id();
    sqlx::query(&q).bind(&id).bind(patient_id).bind(clinic_id).bind(now).bind(now).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    tx.log("patient_clinics", &format!("{patient_id}:{clinic_id}"), "upsert", &json!({"last_visit_at": now})).await
}

pub async fn get(db: &Db, id: &str) -> Result<Patient> {
    let r: Row = sqlx::query_as(&db.sql(&format!("SELECT {COLS} FROM patients WHERE id = ? AND deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    Ok(r.into())
}

/// By name, phone (any part) or MRN. Newest first.
pub async fn search(db: &Db, q: &str, limit: i64) -> Result<Vec<Patient>> {
    let t = q.trim();
    let rows: Vec<Row> = if t.is_empty() {
        sqlx::query_as(&db.sql(&format!("SELECT {COLS} FROM patients WHERE deleted_at IS NULL AND status = 'active' ORDER BY id DESC LIMIT ?")))
            .bind(limit)
            .fetch_all(db.pool())
            .await?
    } else {
        let like = format!("%{}%", t.to_lowercase());
        let digits: String = t.chars().filter(char::is_ascii_digit).collect();
        let phone_like = if digits.len() >= 4 { format!("%{digits}%") } else { "~".into() };
        sqlx::query_as(&db.sql(&format!(
            "SELECT {COLS} FROM patients WHERE deleted_at IS NULL AND status = 'active' AND (LOWER(full_name) LIKE ? OR LOWER(mrn) LIKE ? OR phone_e164 LIKE ? \
             OR id IN (SELECT patient_id FROM patient_identifiers WHERE LOWER(value) LIKE ? AND deleted_at IS NULL)) ORDER BY id DESC LIMIT ?"
        )))
        .bind(&like)
        .bind(&like)
        .bind(phone_like)
        .bind(&like)
        .bind(limit)
        .fetch_all(db.pool())
        .await?
    };
    Ok(rows.into_iter().map(Patient::from).collect())
}

/// Patients sharing a phone (a family can share one).
pub async fn by_phone(db: &Db, phone: &str) -> Result<Vec<Patient>> {
    let rows: Vec<Row> = sqlx::query_as(&db.sql(&format!(
        "SELECT {COLS} FROM patients WHERE (phone_e164 = ? OR id IN (SELECT patient_id FROM patient_contacts WHERE value_e164 = ? AND deleted_at IS NULL)) \
         AND deleted_at IS NULL AND status = 'active' ORDER BY mrn"
    )))
    .bind(normalize_phone(phone))
    .bind(normalize_phone(phone))
    .fetch_all(db.pool())
    .await?;
    Ok(rows.into_iter().map(Patient::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_gender_age() {
        assert_eq!(normalize_phone("98000 00001"), "+919800000001");
        assert_eq!(normalize_phone("+91 98000-00001"), "+919800000001");
        assert_eq!(normalize_phone("919800000001"), "+919800000001");
        assert_eq!(gender("F"), Some("female"));
        assert_eq!(age_on("1985-12-23", "2026-12-22"), Some(40));
        assert_eq!(age_on("1985-12-22", "2026-12-22"), Some(41));
    }
}
