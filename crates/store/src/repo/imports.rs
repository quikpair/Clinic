//! Bringing in patients, services, departments, doctors and their hours, lab tests, scans, medicines, suppliers and
//! shelf stock from a CSV (today's Settings › Data import;
//! mock-up import.html, port step 9b). Checking a file does the whole import and undoes it, so what Check says is what
//! Import does. Good rows are saved together; rows with a problem are left out and listed.

use super::catalog::{self, RangeInput, ScanInput, TestInput};
use super::doctors::{self, ClinicFee, DoctorInput, Session};
use super::lab::{V, insert, update};
use super::patients::{self, NewPatient};
use super::stock::{self, NewMedicine, SupplierIn, counter_location};
use crate::{Db, Result, StoreError, Tx, today};
use clinicflow_domain::{import, new_id};
use serde::Serialize;
use std::collections::HashMap;

/// Rows in one file.
pub const MAX_ROWS: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Done {
    Added,
    Updated,
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    /// The line in the file, as a spreadsheet numbers it.
    pub line: usize,
    /// The row's name, to find it by.
    pub row: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub added: usize,
    pub updated: usize,
    pub problems: Vec<Problem>,
    pub saved: bool,
}

pub struct Input<'a> {
    pub kind: &'a str,
    pub text: &'a str,
    /// Field → column of the file.
    pub columns: &'a HashMap<String, usize>,
    pub clinic_id: &'a str,
    pub user_id: &'a str,
    /// false: only check.
    pub save: bool,
}

/// One row of the file, by field.
struct Row<'a> {
    cells: &'a [String],
    columns: &'a HashMap<String, usize>,
}

fn bad(m: impl Into<String>) -> StoreError {
    StoreError::Invalid(m.into())
}

impl Row<'_> {
    fn text(&self, key: &str) -> Option<String> {
        let c = self.cells.get(*self.columns.get(key)?)?.trim();
        // How spreadsheets and old systems write "nothing".
        (!matches!(c.to_lowercase().as_str(), "" | "-" | "--" | "na" | "n/a" | "null" | "nil")).then(|| c.to_owned())
    }
    fn need(&self, key: &str, what: &str) -> Result<String> {
        self.text(key).ok_or_else(|| bad(format!("{what} is missing")))
    }
    fn read<T>(&self, key: &str, what: &str, f: impl Fn(&str) -> Option<T>) -> Result<Option<T>> {
        self.text(key).map(|t| f(&t).ok_or_else(|| bad(format!("{what} “{t}” cannot be read")))).transpose()
    }
}

pub async fn run(db: &Db, i: &Input<'_>) -> Result<Outcome> {
    let list = import::list(i.kind).ok_or(StoreError::NotFound)?;
    if let Some(f) = list.fields.iter().find(|f| f.required && !i.columns.contains_key(f.key)) {
        return Err(bad(format!("Choose the column for {}", f.label)));
    }
    let rows = import::read(i.text);
    let rows = rows.get(1..).unwrap_or_default();
    if rows.is_empty() {
        return Err(bad("The file has headings but no rows"));
    }
    if rows.len() > MAX_ROWS {
        return Err(bad(format!("The file has {} rows. Split it into files of at most {MAX_ROWS}.", rows.len())));
    }
    let mut out = Outcome { added: 0, updated: 0, problems: vec![], saved: i.save };
    match i.kind {
        "lab_tests" => super::lab::provision(db).await?,
        "scans" => super::radiology::provision(db).await?,
        _ => {}
    }
    let mut tx = db.begin().await?;
    let loc = if i.kind == "opening_stock" { counter_location(&mut tx, i.clinic_id).await? } else { String::new() };
    for (line, cells) in rows {
        let r = Row { cells, columns: i.columns };
        let done = match i.kind {
            "patients" => patient(&mut tx, &r, i).await,
            "services" => service(&mut tx, &r).await,
            "departments" => department(&mut tx, &r, i).await,
            "doctors" => doctor(&mut tx, &r, i).await,
            "doctor_hours" => doctor_hours(&mut tx, &r, i).await,
            "lab_tests" => lab_test(&mut tx, &r).await,
            "scans" => scan(&mut tx, &r).await,
            "medicines" => medicine(&mut tx, &r).await,
            "suppliers" => supplier(&mut tx, &r, i).await,
            _ => shelf(&mut tx, &r, &loc, i).await,
        };
        match done {
            Ok(Done::Added) => out.added += 1,
            Ok(Done::Updated) => out.updated += 1,
            // Each row is checked fully before it writes, so a refused row has changed nothing.
            Err(StoreError::Invalid(reason) | StoreError::Conflict(reason)) => {
                let row = r.text("name").or_else(|| r.text("medicine")).or_else(|| r.text("doctor")).unwrap_or_default();
                out.problems.push(Problem { line: *line, row, reason });
            }
            // Anything else (the database itself) stops the import; nothing is saved.
            Err(e) if e.is_unique_violation() => {
                return Err(bad(format!("Line {line}: its code or number belongs to something removed earlier. Change it and check again.")));
            }
            Err(e) => return Err(e),
        }
    }
    if i.save {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(out)
}

async fn found(tx: &mut Tx, sql: &str, value: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(&tx.sql(sql)).bind(value).fetch_optional(&mut *tx.tx).await?)
}

/// One phone number. Spreadsheets turn numbers into `9876543210.0` (read) or `9.87654E+09` (lost, so refused).
fn phone(typed: &str) -> Option<String> {
    let t = typed.strip_suffix(".0").unwrap_or(typed);
    if !t.chars().all(|c| c.is_ascii_digit() || " +-()".contains(c)) {
        return None;
    }
    let p = patients::normalize_phone(t);
    (12..=16).contains(&p.len()).then_some(p)
}

async fn patient(tx: &mut Tx, r: &Row<'_>, i: &Input<'_>) -> Result<Done> {
    let name = r.need("name", "Name")?;
    let family_name = r.text("family_name");
    let gender = r.read("gender", "Gender", |g| {
        let g = g.to_lowercase();
        Some(match g.as_str() {
            "man" | "boy" => "male",
            "woman" | "girl" => "female",
            "t" | "transgender" => "other",
            g => patients::gender(g)?,
        })
    })?;
    let birth_date = r.read("birth_date", "Date of birth", import::date)?;
    if birth_date.as_ref().is_some_and(|b| *b > today()) {
        return Err(bad("The date of birth is in the future"));
    }
    let age = r.read("age", "Age", |a| import::whole(a).filter(|a| (0..=130).contains(a)))?;
    let phone = r.read("phone", "Mobile number", phone)?;
    let email = r.read("email", "Email", |e| e.contains('@').then(|| e.to_owned()))?;
    let file_no = r.text("file_no");
    if let Some(f) = &file_no
        && found(tx, "SELECT patient_id FROM patient_identifiers WHERE system = 'local_legacy' AND value = ?", f).await?.is_some()
    {
        return Err(StoreError::Conflict(format!("Old number {f} is already here")));
    }
    let full = [Some(name.as_str()), family_name.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    // Without an old number, the same name on the same phone is the same person.
    if file_no.is_none() {
        let same: Option<String> =
            sqlx::query_scalar(&tx.sql("SELECT mrn FROM patients WHERE LOWER(full_name) = ? AND COALESCE(phone_e164, '') = ? AND deleted_at IS NULL LIMIT 1"))
                .bind(full.to_lowercase())
                .bind(phone.clone().unwrap_or_default())
                .fetch_optional(&mut *tx.tx)
                .await?;
        if let Some(mrn) = same {
            return Err(StoreError::Conflict(format!("Already here as {mrn}")));
        }
    }
    let p = NewPatient {
        given_name: Some(name),
        family_name,
        phone,
        birth_date,
        age,
        gender: gender.map(String::from),
        email,
        line1: r.text("address"),
        city: r.text("city"),
        file_no,
        ..Default::default()
    };
    patients::create(tx, &p, Some(i.clinic_id), Some(i.user_id)).await?;
    Ok(Done::Added)
}

/// GST as a whole percent India uses.
fn gst(r: &Row<'_>) -> Result<Option<i64>> {
    r.read("tax_rate", "GST", |t| import::whole(t).filter(|t| [0, 5, 12, 18, 28].contains(t)))
}

fn code(r: &Row<'_>) -> Result<Option<String>> {
    r.read("code", "Code", |c| (c.chars().count() <= 40).then(|| c.to_uppercase()))
}

/// The row already here: by its code, else by its name.
async fn existing(tx: &mut Tx, table: &str, code: &Option<String>, name: &str) -> Result<Option<String>> {
    if let Some(c) = code
        && let Some(id) = found(tx, &format!("SELECT id FROM {table} WHERE UPPER(code) = ? AND deleted_at IS NULL"), c).await?
    {
        return Ok(Some(id));
    }
    found(tx, &format!("SELECT id FROM {table} WHERE LOWER(name) = ? AND deleted_at IS NULL ORDER BY code LIMIT 1"), &name.to_lowercase()).await
}

/// A code made from the name, for lists without codes.
fn made_code(name: &str, id: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).take(8).collect::<String>().to_uppercase() + &id[id.len() - 4..].to_uppercase()
}

async fn service(tx: &mut Tx, r: &Row<'_>) -> Result<Done> {
    let name = r.need("name", "Service")?;
    let price = r.read("price", "Price", import::rupees)?.ok_or_else(|| bad("Price is missing"))?;
    if price < 0 {
        return Err(bad("The price is below zero"));
    }
    let (code, tax) = (code(r)?, gst(r)?);
    if let Some(id) = existing(tx, "services", &code, &name).await? {
        let mut set = vec![("default_price", V::N(Some(price))), ("is_active", V::N(Some(1)))];
        if tax.is_some() {
            set.push(("tax_rate", V::N(tax)));
        }
        update(tx, "services", &id, &set).await?;
        return Ok(Done::Updated);
    }
    let id = new_id();
    let code = code.unwrap_or_else(|| made_code(&name, &id));
    insert(
        tx,
        "services",
        &id,
        &[
            ("code", V::T(Some(&code))),
            ("name", V::T(Some(&name))),
            ("category", V::T(Some("Other"))),
            ("module", V::T(Some("billing"))),
            ("default_price", V::N(Some(price))),
            ("tax_rate", V::N(Some(tax.unwrap_or(0)))),
            ("is_practitioner_fee", V::N(Some(0))),
            ("is_active", V::N(Some(1))),
        ],
    )
    .await?;
    Ok(Done::Added)
}

/// A department of this clinic by its code or name.
async fn department_of(tx: &mut Tx, clinic: &str, which: &str) -> Result<Option<String>> {
    let q = tx.sql("SELECT id FROM departments WHERE clinic_id = ? AND deleted_at IS NULL AND (UPPER(code) = ? OR LOWER(name) = ?) ORDER BY CASE WHEN UPPER(code) = ? THEN 0 ELSE 1 END LIMIT 1");
    let code = which.to_uppercase();
    Ok(sqlx::query_scalar(&q).bind(clinic).bind(&code).bind(which.to_lowercase()).bind(&code).fetch_optional(&mut *tx.tx).await?)
}

async fn department(tx: &mut Tx, r: &Row<'_>, i: &Input<'_>) -> Result<Done> {
    let name = r.need("name", "Department")?;
    let code = r.read("code", "Code", |c| (c.len() <= 16 && c.chars().all(|c| c.is_ascii_alphanumeric())).then(|| c.to_uppercase()))?;
    let old = match &code {
        Some(c) => department_of(tx, i.clinic_id, c).await?,
        None => None,
    };
    let old = match old {
        Some(o) => Some(o),
        None => department_of(tx, i.clinic_id, &name).await?,
    };
    if let Some(id) = old {
        // Its code is printed and typed by staff; the file only corrects the name.
        update(tx, "departments", &id, &[("name", V::T(Some(&name))), ("status", V::T(Some("active")))]).await?;
        return Ok(Done::Updated);
    }
    let id = new_id();
    let code = code.unwrap_or_else(|| made_code(&name, &id));
    let cols = [("clinic_id", V::T(Some(i.clinic_id))), ("code", V::T(Some(&code))), ("name", V::T(Some(&name))), ("status", V::T(Some("active")))];
    insert(tx, "departments", &id, &cols).await?;
    Ok(Done::Added)
}

/// A doctor's name without "Dr." or "Ms.", to compare.
fn bare(name: &str) -> String {
    let n = name.trim().to_lowercase();
    let n = n.replace('.', ". ");
    let mut words: Vec<&str> = n.split_whitespace().collect();
    if words.len() > 1 && matches!(words[0].trim_end_matches('.'), "dr" | "mr" | "mrs" | "ms" | "prof") {
        words.remove(0);
    }
    words.join(" ")
}

/// A doctor by registration number or name. Two doctors with one name are not guessed between.
async fn doctor_by(tx: &mut Tx, registration: Option<&str>, name: Option<&str>) -> Result<Option<String>> {
    let all: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, name, registration_no FROM practitioners WHERE deleted_at IS NULL").fetch_all(&mut *tx.tx).await?;
    if let Some(r) = registration
        && let Some(d) = all.iter().find(|d| d.2.as_deref().is_some_and(|x| x.trim().eq_ignore_ascii_case(r)))
    {
        return Ok(Some(d.0.clone()));
    }
    let Some(name) = name.map(bare) else { return Ok(None) };
    // The same name with another registration number is another doctor.
    let same: Vec<_> = all
        .iter()
        .filter(|d| bare(&d.1) == name)
        .filter(|d| !matches!((registration, d.2.as_deref().map(str::trim).filter(|x| !x.is_empty())), (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b)))
        .collect();
    match same.as_slice() {
        [] => Ok(None),
        [d] => Ok(Some(d.0.clone())),
        _ => Err(bad("Two doctors here have this name. Give the registration number.")),
    }
}

async fn doctor(tx: &mut Tx, r: &Row<'_>, i: &Input<'_>) -> Result<Done> {
    let name = r.need("name", "Doctor")?;
    let registration_no = r.text("registration_no");
    let phone = r.read("phone", "Phone", phone)?;
    let email = r.read("email", "Email", |e| e.contains('@').then(|| e.to_owned()))?;
    let fee = r.read("fee", "Consultation fee", |f| import::rupees(f).filter(|f| (0..=10_000_000).contains(f)))?;
    let dept = match r.text("department") {
        Some(d) => Some(
            department_of(tx, i.clinic_id, &d).await?.ok_or_else(|| bad(format!("“{d}” is not a department of this clinic. Import the departments first.")))?,
        ),
        None => None,
    };
    if let Some(id) = doctor_by(tx, registration_no.as_deref(), Some(&name)).await? {
        let q = tx.sql("SELECT id FROM practitioner_clinics WHERE practitioner_id = ? AND clinic_id = ? AND deleted_at IS NULL");
        let link: Option<String> = sqlx::query_scalar(&q).bind(&id).bind(i.clinic_id).fetch_optional(&mut *tx.tx).await?;
        match link {
            Some(l) => {
                let mut set = vec![("is_active", V::N(Some(1)))];
                if fee.is_some() {
                    set.push(("consultation_fee", V::N(fee)));
                }
                if dept.is_some() {
                    set.push(("department_id", V::T(dept.as_deref())));
                }
                update(tx, "practitioner_clinics", &l, &set).await?;
            }
            None => at_clinic(tx, &id, i.clinic_id, fee, dept.as_deref()).await?,
        }
        return Ok(Done::Updated);
    }
    let lower = name.to_lowercase();
    // Doctors are shown as "Dr. Name"; other titles stay as written.
    let titled = ["mr.", "mrs.", "ms.", "prof.", "mr ", "mrs ", "ms ", "prof "].iter().any(|t| lower.starts_with(t));
    let shown = if titled {
        name
    } else {
        let rest = if lower.starts_with("dr.") || lower.starts_with("dr ") { name[3..].trim() } else { name.as_str() };
        format!("Dr. {rest}")
    };
    let d = DoctorInput {
        name: shown,
        qualification: r.text("qualification"),
        speciality: r.text("speciality"),
        registration_no,
        phone,
        email,
        ..Default::default()
    };
    let id = doctors::add_doctor_in(tx, &d, None, "active").await?;
    at_clinic(tx, &id, i.clinic_id, fee, dept.as_deref()).await?;
    Ok(Done::Added)
}

async fn at_clinic(tx: &mut Tx, doctor: &str, clinic: &str, fee: Option<i64>, dept: Option<&str>) -> Result<()> {
    let f = ClinicFee { clinic_id: clinic.into(), consultation_fee: fee, ..Default::default() };
    doctors::put_clinic(tx, doctor, &f, dept, None).await
}

async fn doctor_hours(tx: &mut Tx, r: &Row<'_>, i: &Input<'_>) -> Result<Done> {
    let which = r.need("doctor", "Doctor")?;
    let days = r.read("days", "Days", import::days)?.ok_or_else(|| bad("Days is missing"))?;
    let from = r.read("start_time", "From", import::time)?.ok_or_else(|| bad("From is missing"))?;
    let to = r.read("end_time", "To", import::time)?.ok_or_else(|| bad("To is missing"))?;
    let max = r.read("max_tokens", "Most tokens", import::whole)?;
    let mode = r.read("booking", "Time slots or token", |b| {
        let b = b.to_lowercase();
        if b.contains("token") || b.contains("walk") {
            Some("token")
        } else if b.contains("slot") || b.contains("time") || b.contains("appointment") {
            Some("slot")
        } else {
            None
        }
    })?;
    let mode = mode.unwrap_or(if max.is_some() { "token" } else { "slot" });
    let minutes = r.read("minutes", "Minutes per patient", import::whole)?.unwrap_or(15);
    let new: Vec<Session> = days
        .iter()
        .map(|d| Session {
            weekday: *d,
            start_time: from.clone(),
            end_time: to.clone(),
            booking_mode: mode.into(),
            slot_minutes: minutes,
            max_bookings: max.filter(|_| mode == "token"),
        })
        .collect();
    doctors::check_week(&new)?;
    let found = match doctor_by(tx, Some(&which), None).await? {
        Some(d) => Some(d),
        None => doctor_by(tx, None, Some(&which)).await?,
    };
    let id = found.ok_or_else(|| bad(format!("“{which}” is not in the doctor list. Import the doctors first.")))?;
    let q = tx
        .sql("SELECT CAST(COUNT(*) AS BIGINT) FROM practitioner_clinics WHERE practitioner_id = ? AND clinic_id = ? AND is_active = 1 AND deleted_at IS NULL");
    let here: i64 = sqlx::query_scalar(&q).bind(&id).bind(i.clinic_id).fetch_one(&mut *tx.tx).await?;
    if here == 0 {
        return Err(bad(format!("{which} does not work in this clinic yet. Import the doctors into it first.")));
    }
    // The doctor's hours everywhere: nobody is in two places at once.
    let q = tx.sql(
        "SELECT s.weekday, s.start_time, s.end_time, c.name FROM practitioner_schedules s JOIN clinics c ON c.id = s.clinic_id \
         WHERE s.practitioner_id = ? AND s.is_active = 1 AND s.deleted_at IS NULL",
    );
    let old: Vec<(i64, String, String, String)> = sqlx::query_as(&q).bind(&id).fetch_all(&mut *tx.tx).await?;
    if let Some(o) = old.iter().find(|o| days.contains(&o.0) && o.1 < to && from < o.2) {
        return Err(StoreError::Conflict(format!("Already has hours on {} from {} to {} at {}", doctors::DAYS[(o.0 - 1) as usize], o.1, o.2, o.3)));
    }
    for s in &new {
        doctors::add_session(tx, &id, i.clinic_id, s).await?;
    }
    Ok(Done::Added)
}

/// Put what the file gives over what is there.
fn over(to: &mut String, from: Option<String>) {
    if let Some(f) = from {
        *to = f;
    }
}

async fn lab_test(tx: &mut Tx, r: &Row<'_>) -> Result<Done> {
    let name = r.need("name", "Test")?;
    let price = r.read("price", "Price", import::rupees)?.ok_or_else(|| bad("Price is missing"))?;
    let code = code(r)?;
    let old = existing(tx, "lab_tests", &code, &name).await?;
    let (low, high, text) = (r.text("low"), r.text("high"), r.text("text"));
    let mut t = match &old {
        Some(id) => catalog::test_now(tx, id).await?,
        None => TestInput {
            code: code.unwrap_or_else(|| made_code(&name, &new_id())),
            specimen_type: "blood".into(),
            result_type: if text.is_some() { "text" } else { "numeric" }.into(),
            // As many places as its normal values are written with.
            decimals: [&low, &high].into_iter().flatten().filter_map(|v| v.split_once('.').map(|x| x.1.len() as i64)).max().unwrap_or(1).clamp(1, 3),
            tat_hours: 24,
            ..Default::default()
        },
    };
    if t.panel {
        return Err(bad("This is a panel. Change it in Settings, Lab tests"));
    }
    (t.name, t.price, t.orderable, t.active) = (name, Some(price), true, true);
    over(&mut t.section, r.text("section"));
    over(&mut t.specimen_type, r.read("specimen_type", "Sample", |s| Some(s.to_lowercase()).filter(|s| catalog::SPECIMENS.contains(&s.as_str())))?);
    over(&mut t.container, r.text("container"));
    over(&mut t.unit, r.text("unit"));
    if low.is_some() || high.is_some() || text.is_some() {
        t.ranges = vec![RangeInput {
            sex: "any".into(),
            low: low.unwrap_or_default(),
            high: high.unwrap_or_default(),
            text: text.unwrap_or_default(),
            ..Default::default()
        }];
    }
    catalog::save_test_in(tx, old.as_deref(), &t).await?;
    Ok(if old.is_some() { Done::Updated } else { Done::Added })
}

async fn scan(tx: &mut Tx, r: &Row<'_>) -> Result<Done> {
    let name = r.need("name", "Scan")?;
    let price = r.read("price", "Price", import::rupees)?.ok_or_else(|| bad("Price is missing"))?;
    let modality = r.read("modality", "Kind", import::modality)?.ok_or_else(|| bad("Kind is missing"))?;
    let minutes = r.read("minutes", "Minutes", import::whole)?;
    let code = code(r)?;
    let old = existing(tx, "radiology_services", &code, &name).await?;
    let mut s = match &old {
        Some(id) => catalog::scan_now(tx, id).await?,
        None => ScanInput { code: code.unwrap_or_else(|| made_code(&name, &new_id())), duration_minutes: 15, ..Default::default() },
    };
    (s.name, s.price, s.modality, s.active) = (name, Some(price), modality.into(), true);
    s.duration_minutes = minutes.unwrap_or(s.duration_minutes);
    over(&mut s.body_site, r.text("body_site"));
    over(&mut s.preparation, r.text("preparation"));
    catalog::save_scan_in(tx, old.as_deref(), &s).await?;
    Ok(if old.is_some() { Done::Updated } else { Done::Added })
}

async fn medicine(tx: &mut Tx, r: &Row<'_>) -> Result<Done> {
    let name = r.need("name", "Medicine")?;
    let pack =
        r.read("pack_size", "Units in a pack", |p| import::whole(p).filter(|p| (1..=10_000).contains(p)))?.ok_or_else(|| bad("Units in a pack is missing"))?;
    let mrp = r.read("mrp", "MRP", |m| import::rupees(m).filter(|m| *m > 0))?;
    let (code, tax) = (code(r)?, gst(r)?);
    let form = r.text("form").map(|f| f.to_lowercase());
    let schedule = r.read("schedule", "Schedule", |s| {
        let s = s.to_lowercase().replace("schedule", "").trim().to_owned();
        ["otc", "g", "h", "h1", "x"].contains(&s.as_str()).then_some(s)
    })?;
    let reorder = r.read("reorder_level", "Reorder level", |n| import::whole(n).filter(|n| *n >= 0))?;
    let (generic, hsn) = (r.text("generic_name"), r.text("hsn_code"));
    let barcodes: Vec<String> = r.text("barcode").map(|b| b.split([',', ';', ' ']).filter(|b| !b.is_empty()).map(String::from).collect()).unwrap_or_default();
    if let Some(id) = existing(tx, "medicines", &code, &name).await? {
        let mut set = vec![("pack_size", V::N(Some(pack))), ("is_active", V::N(Some(1)))];
        let texts = [("generic_name", &generic), ("hsn_code", &hsn), ("form", &form), ("schedule", &schedule)];
        set.extend(texts.into_iter().filter(|t| t.1.is_some()).map(|(k, v)| (k, V::T(v.as_deref()))));
        let numbers = [("tax_rate", tax), ("reorder_level", reorder), ("default_mrp", mrp.map(|m| m / pack))];
        set.extend(numbers.into_iter().filter(|n| n.1.is_some()).map(|(k, v)| (k, V::N(v))));
        if let Some(s) = &schedule {
            set.push(("requires_prescription", V::N(Some(i64::from(s != "otc")))));
        }
        update(tx, "medicines", &id, &set).await?;
        // A file adds barcodes; it never takes one off.
        if !barcodes.is_empty() {
            let mut all: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT barcode FROM medicine_barcodes WHERE medicine_id = ? AND deleted_at IS NULL"))
                .bind(&id)
                .fetch_all(&mut *tx.tx)
                .await?;
            all.extend(barcodes);
            stock::set_barcodes(tx, &id, &all).await?;
        }
        return Ok(Done::Updated);
    }
    let form = form.unwrap_or_else(|| "tablet".into());
    let unit = match form.as_str() {
        "tablet" => "tab",
        "capsule" => "cap",
        "syrup" | "suspension" | "drops" => "bottle",
        "sachet" => "sachet",
        "injection" => "vial",
        _ => "unit",
    };
    let m = NewMedicine {
        name,
        generic_name: generic,
        form,
        pack_size: pack,
        unit: unit.into(),
        tax_rate: tax.unwrap_or(12),
        schedule: schedule.unwrap_or_else(|| "otc".into()),
        reorder_level: reorder.unwrap_or(0),
        reorder_quantity: 0,
        mrp_per_pack: mrp,
        hsn_code: hsn,
        barcodes,
    };
    let id = stock::add_medicine(tx, &m).await?;
    if let Some(c) = code {
        update(tx, "medicines", &id, &[("code", V::T(Some(&c)))]).await?;
    }
    Ok(Done::Added)
}

async fn supplier(tx: &mut Tx, r: &Row<'_>, i: &Input<'_>) -> Result<Done> {
    let name = r.need("name", "Supplier")?;
    let gstin = r.read("gstin", "GSTIN", |g| {
        let g = g.to_uppercase();
        (g.len() == 15 && g.chars().all(|c| c.is_ascii_alphanumeric())).then_some(g)
    })?;
    let owed = r.read("owed", "What we owe", import::rupees)?.unwrap_or(0);
    let (phone, address) = (r.text("phone"), r.text("address"));
    if let Some(id) = found(tx, "SELECT id FROM suppliers WHERE LOWER(name) = ? AND deleted_at IS NULL LIMIT 1", &name.to_lowercase()).await? {
        let mut set = vec![("is_active", V::N(Some(1)))];
        let texts = [("gstin", &gstin), ("phone", &phone), ("address", &address)];
        set.extend(texts.into_iter().filter(|t| t.1.is_some()).map(|(k, v)| (k, V::T(v.as_deref()))));
        update(tx, "suppliers", &id, &set).await?;
        return Ok(Done::Updated);
    }
    let id = stock::add_supplier(tx, &SupplierIn { name, gstin, phone, address }).await?;
    if owed != 0 {
        stock::ledger(tx, &id, "opening", (None, None), owed, None, Some("Owed before ClinicFlow"), &today(), i.user_id).await?;
    }
    Ok(Done::Added)
}

async fn shelf(tx: &mut Tx, r: &Row<'_>, loc: &str, i: &Input<'_>) -> Result<Done> {
    let which = r.need("medicine", "Medicine")?;
    let batch = r.need("batch_no", "Batch")?.to_uppercase();
    let expiry = r.read("expiry", "Expiry", import::expiry)?.ok_or_else(|| bad("Expiry is missing"))?;
    if expiry <= today() {
        return Err(bad(format!("Batch {batch} has expired")));
    }
    let units = r.read("quantity", "Units", |q| import::whole(q).filter(|q| (1..=10_000_000).contains(q)))?.ok_or_else(|| bad("Units is missing"))?;
    let mrp = r.read("mrp", "MRP", |m| import::rupees(m).filter(|m| *m > 0))?.ok_or_else(|| bad("MRP is missing"))?;
    let cost = r.read("cost", "Cost", |m| import::rupees(m).filter(|m| *m >= 0))?.unwrap_or(0);
    if cost > mrp {
        return Err(bad("The cost is above the MRP"));
    }
    let id = existing(tx, "medicines", &Some(which.to_uppercase()), &which)
        .await?
        .ok_or_else(|| bad(format!("“{which}” is not in the medicine list. Import the medicines first.")))?;
    let pack: i64 = sqlx::query_scalar(&tx.sql("SELECT pack_size FROM medicines WHERE id = ?")).bind(&id).fetch_one(&mut *tx.tx).await?;
    let (mrp, cost) = (mrp / pack, cost / pack);
    if mrp == 0 {
        return Err(bad("The MRP is too small for the units in a pack"));
    }
    let old: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT id FROM stock_batches WHERE medicine_id = ? AND batch_no = ? AND expiry_date = ? AND deleted_at IS NULL"))
            .bind(&id)
            .bind(&batch)
            .bind(&expiry)
            .fetch_optional(&mut *tx.tx)
            .await?;
    let batch_id = match old {
        Some(b) => {
            let here: i64 =
                sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM stock WHERE batch_id = ? AND location_id = ? AND deleted_at IS NULL"))
                    .bind(&b)
                    .bind(loc)
                    .fetch_one(&mut *tx.tx)
                    .await?;
            if here > 0 {
                return Err(StoreError::Conflict(format!("Batch {batch} is already on the shelf")));
            }
            b
        }
        None => {
            let b = new_id();
            insert(
                tx,
                "stock_batches",
                &b,
                &[
                    ("medicine_id", V::T(Some(&id))),
                    ("batch_no", V::T(Some(&batch))),
                    ("expiry_date", V::T(Some(&expiry))),
                    ("mrp", V::N(Some(mrp))),
                    ("purchase_price", V::N(Some(cost))),
                    ("supplier_id", V::T(None)),
                    ("status", V::T(Some("active"))),
                ],
            )
            .await?;
            b
        }
    };
    stock::post(tx, loc, &batch_id, &id, &[("available", units)], "opening_stock", (Some("import"), None), Some("Imported"), i.user_id).await?;
    Ok(Done::Added)
}
