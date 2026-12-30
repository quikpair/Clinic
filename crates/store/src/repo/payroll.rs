//! The staff record and salary (doc 13 §3 and §4). The sums are in `clinicflow_domain::payroll`; the days come from
//! [`super::attendance`]. None of these tables is copied to clinic PCs.

use super::admin::Scope;
use super::attendance::{self as att, DayInfo, PersonMonth, halves_text, month_words, short_day};
use super::expenses;
use super::lab::{V, insert, update};
use super::notifications::notify_clinic;
use crate::seal::Sealer;
use crate::{Db, Result, StoreError, Tx, day_ms, day_of, now_ms, today};
use clinicflow_domain::attendance::Status;
use clinicflow_domain::booking::add_days;
use clinicflow_domain::payroll::{Pay, Per, Sum, Time, advance_due, work_out};
use clinicflow_domain::pdf::{Pdf, encode, wrap};
use clinicflow_domain::roles::Role;
use clinicflow_domain::{Paise, new_id};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

const DAY: i64 = 86_400_000;

fn bad<T>(msg: impl Into<String>) -> Result<T> {
    Err(StoreError::Invalid(msg.into()))
}

fn conflict<T>(msg: impl Into<String>) -> Result<T> {
    Err(StoreError::Conflict(msg.into()))
}

fn clean(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn one_day<'a>(d: &'a Option<String>, what: &str) -> Result<Option<&'a str>> {
    match clean(d) {
        Some(d) if d.len() != 10 || day_ms(d) == 0 => bad(format!("{what}: pick the day")),
        d => Ok(d),
    }
}

async fn exists(tx: &mut Tx, table: &str, id: &str) -> Result<bool> {
    let q = tx.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {table} WHERE id = ?"));
    let n: i64 = sqlx::query_scalar(&q).bind(id).fetch_one(&mut *tx.tx).await?;
    Ok(n > 0)
}

// ---------------------------------------------------------------- the staff record

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bank {
    pub holder: String,
    pub bank: String,
    pub account: String,
    pub ifsc: String,
}

#[derive(Debug, Clone, Default, Serialize, sqlx::FromRow)]
pub struct Profile {
    pub designation: Option<String>,
    pub joined_on: Option<String>,
    pub left_on: Option<String>,
    pub address: Option<String>,
    pub emergency_contact: Option<String>,
    /// "HDFC Bank, ending 4321"
    pub bank_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Document {
    pub id: String,
    pub name: String,
    pub number: Option<String>,
    pub expires_on: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Record {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub profile: Profile,
    pub documents: Vec<Document>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ProfileIn {
    pub designation: Option<String>,
    pub joined_on: Option<String>,
    pub left_on: Option<String>,
    pub address: Option<String>,
    pub emergency_contact: Option<String>,
    /// None: leave the bank account as it is. An empty account number: forget it.
    pub bank: Option<Bank>,
}

pub async fn record(db: &Db, scope: &Scope, user_id: &str) -> Result<Record> {
    att::check_person(db, scope, user_id).await?;
    let name: String = sqlx::query_scalar(&db.sql("SELECT name FROM users WHERE id = ?")).bind(user_id).fetch_one(db.pool()).await?;
    let q = db.sql("SELECT designation, joined_on, left_on, address, emergency_contact, bank_hint FROM staff_profiles WHERE id = ? AND deleted_at IS NULL");
    let profile: Option<Profile> = sqlx::query_as(&q).bind(user_id).fetch_optional(db.pool()).await?;
    let q =
        db.sql("SELECT id, name, number, expires_on FROM staff_documents WHERE user_id = ? AND deleted_at IS NULL ORDER BY COALESCE(expires_on, '9999'), name");
    let documents = sqlx::query_as(&q).bind(user_id).fetch_all(db.pool()).await?;
    Ok(Record { id: user_id.into(), name, profile: profile.unwrap_or_default(), documents })
}

pub async fn save_record(db: &Db, sealer: &Sealer, scope: &Scope, user_id: &str, p: &ProfileIn) -> Result<()> {
    att::check_person(db, scope, user_id).await?;
    let (joined, left) = (one_day(&p.joined_on, "Joined on")?, one_day(&p.left_on, "Left on")?);
    if joined.zip(left).is_some_and(|(j, l)| l < j) {
        return bad("The leaving date is before the joining date");
    }
    for (v, most) in [(&p.designation, 60), (&p.address, 300), (&p.emergency_contact, 120)] {
        if clean(v).is_some_and(|v| v.chars().count() > most) {
            return bad(format!("Keep it under {most} letters"));
        }
    }
    let mut cols = vec![
        ("designation", V::T(clean(&p.designation))),
        ("joined_on", V::T(joined)),
        ("left_on", V::T(left)),
        ("address", V::T(clean(&p.address))),
        ("emergency_contact", V::T(clean(&p.emergency_contact))),
    ];
    let (sealed, hint);
    if let Some(b) = &p.bank {
        let number: String = b.account.chars().filter(|c| !c.is_whitespace()).collect();
        if number.is_empty() {
            cols.extend([("bank_sealed", V::T(None)), ("bank_hint", V::T(None))]);
        } else {
            let ifsc = b.ifsc.trim().to_uppercase();
            if !(6..=20).contains(&number.len()) || !number.bytes().all(|c| c.is_ascii_digit()) {
                return bad("The account number has 6 to 20 digits");
            }
            let good = ifsc.len() == 11
                && ifsc[..4].bytes().all(|c| c.is_ascii_uppercase())
                && ifsc.as_bytes()[4] == b'0'
                && ifsc.bytes().all(|c| c.is_ascii_alphanumeric());
            if !ifsc.is_ascii() || !good {
                return bad("The IFSC code has 11 letters and digits, like HDFC0001234");
            }
            let kept = Bank { holder: b.holder.trim().into(), bank: b.bank.trim().into(), ifsc, account: number.clone() };
            sealed = sealer.seal(&serde_json::to_string(&kept).unwrap_or_default())?;
            let name = if kept.bank.is_empty() { "Account".to_owned() } else { kept.bank };
            hint = format!("{name}, ending {}", &number[number.len() - 4..]);
            cols.extend([("bank_sealed", V::T(Some(&sealed))), ("bank_hint", V::T(Some(&hint)))]);
        }
    }
    let mut tx = db.begin().await?;
    if exists(&mut tx, "staff_profiles", user_id).await? {
        quiet_update(&mut tx, "staff_profiles", user_id, &cols).await?;
    } else {
        quiet_insert(&mut tx, "staff_profiles", user_id, &cols).await?;
    }
    tx.commit().await
}

/// The full account, to pay into; the opening is written in the activity log.
pub async fn bank(db: &Db, sealer: &Sealer, scope: &Scope, user_id: &str) -> Result<Bank> {
    att::check_person(db, scope, user_id).await?;
    let q = db.sql("SELECT bank_sealed FROM staff_profiles WHERE id = ? AND deleted_at IS NULL");
    let sealed: Option<Option<String>> = sqlx::query_scalar(&q).bind(user_id).fetch_optional(db.pool()).await?;
    let sealed = sealed.flatten().ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    tx.log("staff_profiles", user_id, "update", &serde_json::json!({"bank_account": "opened"})).await?;
    tx.commit().await?;
    serde_json::from_str(&sealer.open(&sealed)?).map_err(|_| StoreError::Invalid("The bank account could not be read. Please enter it again.".into()))
}

/// The change log is copied to clinic PCs and shown in Activity: it says that private rows changed, never to what.
async fn quiet_update(tx: &mut Tx, table: &str, id: &str, cols: &[(&str, V<'_>)]) -> Result<()> {
    let sets: Vec<String> = cols.iter().map(|(k, _)| format!("{k} = ?")).collect();
    let q = tx.sql(&format!("UPDATE {table} SET {}, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?", sets.join(", ")));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q);
    for (_, v) in cols {
        query = match v {
            V::T(t) => query.bind(*t),
            V::N(n) => query.bind(*n),
        };
    }
    query.bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await?;
    tx.log(table, id, "update", &serde_json::json!({})).await
}

async fn quiet_insert(tx: &mut Tx, table: &str, id: &str, cols: &[(&str, V<'_>)]) -> Result<()> {
    let names: Vec<&str> = cols.iter().map(|(k, _)| *k).collect();
    let marks = vec!["?"; cols.len()].join(", ");
    let q = tx.sql(&format!("INSERT INTO {table} (id, {}, version, updated_at, updated_by_device) VALUES (?, {marks}, 1, ?, ?)", names.join(", ")));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q).bind(id);
    for (_, v) in cols {
        query = match v {
            V::T(t) => query.bind(*t),
            V::N(n) => query.bind(*n),
        };
    }
    query.bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    tx.log(table, id, "insert", &serde_json::json!({})).await
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DocumentIn {
    pub id: String,
    pub name: String,
    pub number: Option<String>,
    pub expires_on: Option<String>,
}

pub async fn save_document(db: &Db, scope: &Scope, user_id: &str, d: &DocumentIn) -> Result<()> {
    att::check_person(db, scope, user_id).await?;
    let name = d.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return bad("Say what the document is, like Nursing council registration");
    }
    let cols = [
        ("user_id", V::T(Some(user_id))),
        ("name", V::T(Some(name))),
        ("number", V::T(clean(&d.number))),
        ("expires_on", V::T(one_day(&d.expires_on, "Valid until")?)),
    ];
    let mut tx = db.begin().await?;
    if d.id.is_empty() {
        quiet_insert(&mut tx, "staff_documents", &new_id(), &cols).await?;
    } else {
        theirs(&mut tx, "staff_documents", &d.id, user_id).await?;
        quiet_update(&mut tx, "staff_documents", &d.id, &cols).await?;
    }
    tx.commit().await
}

async fn theirs(tx: &mut Tx, table: &str, id: &str, user_id: &str) -> Result<()> {
    let q = tx.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {table} WHERE id = ? AND user_id = ? AND deleted_at IS NULL"));
    let n: i64 = sqlx::query_scalar(&q).bind(id).bind(user_id).fetch_one(&mut *tx.tx).await?;
    if n == 0 { Err(StoreError::NotFound) } else { Ok(()) }
}

pub async fn remove_document(db: &Db, scope: &Scope, user_id: &str, id: &str) -> Result<()> {
    att::check_person(db, scope, user_id).await?;
    let mut tx = db.begin().await?;
    theirs(&mut tx, "staff_documents", id, user_id).await?;
    quiet_update(&mut tx, "staff_documents", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await
}

/// Papers that run out within 30 days: the admins are told once for each date.
pub async fn sweep(db: &Db, now: i64) -> Result<usize> {
    let until = add_days(&day_of(now), 30).unwrap_or_default();
    let mut tx = db.begin().await?;
    type Soon = (String, String, String, String, String);
    let q = tx.sql(
        "SELECT d.id, d.name, d.expires_on, u.name, COALESCE((SELECT MIN(c.clinic_id) FROM user_clinics c WHERE c.user_id = u.id AND c.deleted_at IS NULL), '') \
         FROM staff_documents d JOIN users u ON u.id = d.user_id WHERE d.expires_on <= ? AND (d.reminded_for IS NULL OR d.reminded_for <> d.expires_on) \
         AND d.deleted_at IS NULL AND u.deleted_at IS NULL AND u.status = 'active'",
    );
    let soon: Vec<Soon> = sqlx::query_as(&q).bind(until).fetch_all(&mut *tx.tx).await?;
    for (id, name, expires, person, clinic) in &soon {
        let bosses = [Role::CompanyAdmin, Role::ClinicAdmin];
        notify_clinic(
            &mut tx,
            &bosses,
            clinic,
            None,
            "staff.document",
            "A staff document runs out",
            &format!("{person}, {name}: {}", short_day(expires)),
            "/staff",
        )
        .await?;
        quiet_update(&mut tx, "staff_documents", id, &[("reminded_for", V::T(Some(expires)))]).await?;
    }
    tx.commit().await?;
    Ok(soon.len())
}

// ---------------------------------------------------------------- pay

#[derive(Debug, Clone, Serialize)]
pub struct PayFrom {
    pub id: String,
    pub from_month: String,
    pub pay: Pay,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Advance {
    pub id: String,
    pub user_id: String,
    pub amount: i64,
    pub monthly: i64,
    pub given_on: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub role: String,
    pub active: bool,
    /// Newest first.
    pub pay: Vec<PayFrom>,
    pub advances: Vec<Advance>,
    /// Of the advances, still to take back.
    pub owes: i64,
}

fn month_ok(m: &str) -> bool {
    m.len() == 7 && day_ms(&format!("{m}-01")) > 0
}

struct Money {
    pay: HashMap<String, Vec<PayFrom>>,
    advances: HashMap<String, Vec<Advance>>,
    /// Taken back in salaries that count.
    back: HashMap<String, i64>,
}

async fn money(db: &Db) -> Result<Money> {
    let mut pay: HashMap<String, Vec<PayFrom>> = HashMap::new();
    let rows: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT id, user_id, from_month, pay FROM staff_pay WHERE deleted_at IS NULL ORDER BY from_month DESC, updated_at DESC")
            .fetch_all(db.pool())
            .await?;
    for (id, user, from_month, text) in rows {
        let Ok(p) = serde_json::from_str(&text) else { return bad("A salary could not be read") };
        pay.entry(user).or_default().push(PayFrom { id, from_month, pay: p });
    }
    let mut advances: HashMap<String, Vec<Advance>> = HashMap::new();
    let rows: Vec<Advance> =
        sqlx::query_as("SELECT id, user_id, amount, monthly, given_on, note FROM staff_advances WHERE deleted_at IS NULL ORDER BY given_on, id")
            .fetch_all(db.pool())
            .await?;
    for a in rows {
        advances.entry(a.user_id.clone()).or_default().push(a);
    }
    let back: Vec<(String, i64)> = sqlx::query_as(
        "SELECT l.user_id, CAST(SUM(l.advance) AS BIGINT) FROM payroll_lines l JOIN payroll_runs r ON r.id = l.run_id \
         WHERE r.status IN ('approved', 'paid') AND l.deleted_at IS NULL GROUP BY l.user_id",
    )
    .fetch_all(db.pool())
    .await?;
    Ok(Money { pay, advances, back: back.into_iter().collect() })
}

/// Staff › Salary › Pay: everyone who works here, with their pay.
pub async fn people(db: &Db) -> Result<Vec<Person>> {
    let mut m = money(db).await?;
    let all = att::everyone(db, &today()[..7], now_ms()).await?;
    let shown: Vec<PersonMonth> = all.into_iter().filter(|p| p.clinic.is_some() && (p.active || m.pay.contains_key(&p.id))).collect();
    Ok(shown
        .into_iter()
        .map(|p| {
            let advances = m.advances.remove(&p.id).unwrap_or_default();
            let given: i64 = advances.iter().map(|a| a.amount).sum();
            Person {
                owes: (given - m.back.get(&p.id).copied().unwrap_or(0)).max(0),
                pay: m.pay.remove(&p.id).unwrap_or_default(),
                advances,
                role: p.role.into(),
                active: p.active,
                name: p.name,
                id: p.id,
            }
        })
        .collect())
}

/// The status of the salary of this month, if there is one that counts.
async fn run_of(tx: &mut Tx, month: &str) -> Result<Option<(String, String)>> {
    let q = tx.sql("SELECT id, status FROM payroll_runs WHERE month = ? AND status <> 'cancelled' AND deleted_at IS NULL");
    Ok(sqlx::query_as(&q).bind(month).fetch_optional(&mut *tx.tx).await?)
}

/// A person's pay from a month on. Months already approved keep the figures they were approved with.
pub async fn set_pay(db: &Db, user_id: &str, from_month: &str, pay: &Pay, by: &str) -> Result<()> {
    if !month_ok(from_month) {
        return bad("Choose the month it begins");
    }
    if let Some(p) = pay.problem() {
        return bad(p);
    }
    let mut tx = db.begin().await?;
    if !exists(&mut tx, "users", user_id).await? {
        return Err(StoreError::NotFound);
    }
    let q = tx.sql("SELECT MAX(month) FROM payroll_runs WHERE status IN ('approved', 'paid') AND deleted_at IS NULL");
    let done: Option<String> = sqlx::query_scalar(&q).fetch_one(&mut *tx.tx).await?;
    if let Some(d) = done.filter(|d| from_month <= d.as_str()) {
        return conflict(format!("The salary for {} is approved. Choose a later month.", month_words(&d)));
    }
    let text = serde_json::to_string(pay).unwrap_or_default();
    let q = tx.sql("SELECT id FROM staff_pay WHERE user_id = ? AND from_month = ? AND deleted_at IS NULL");
    let there: Option<String> = sqlx::query_scalar(&q).bind(user_id).bind(from_month).fetch_optional(&mut *tx.tx).await?;
    match there {
        Some(id) => quiet_update(&mut tx, "staff_pay", &id, &[("pay", V::T(Some(&text))), ("created_by", V::T(Some(by)))]).await?,
        None => {
            let cols = [("user_id", V::T(Some(user_id))), ("from_month", V::T(Some(from_month))), ("pay", V::T(Some(&text))), ("created_by", V::T(Some(by)))];
            quiet_insert(&mut tx, "staff_pay", &new_id(), &cols).await?;
        }
    }
    tx.commit().await
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AdvanceIn {
    pub amount: i64,
    /// Taken back from each salary.
    pub monthly: i64,
    pub day: String,
    pub account: String,
    pub note: Option<String>,
}

fn moment(day: &str, now: i64) -> Result<i64> {
    let start = day_ms(day);
    if day.len() != 10 || start == 0 || start > now {
        return bad("Pick the day, not later than today");
    }
    Ok(if day == day_of(now) { now } else { start + DAY / 2 })
}

/// Money given ahead of the salary. In the books it is an expense of that day, without the name; the salary it is
/// taken back from is smaller by the same money, so it counts once.
pub async fn give_advance(db: &Db, user_id: &str, a: &AdvanceIn, by: &str, now: i64) -> Result<()> {
    if a.amount <= 0 {
        return bad("Give the amount");
    }
    if a.monthly <= 0 || a.monthly > a.amount {
        return bad("Take back each month: more than nothing, and not more than the advance");
    }
    let at = moment(&a.day, now)?;
    let q = db.sql("SELECT clinic_id FROM user_clinics WHERE user_id = ? AND deleted_at IS NULL ORDER BY is_default DESC, clinic_id LIMIT 1");
    let clinic: Option<String> = sqlx::query_scalar(&q).bind(user_id).fetch_optional(db.pool()).await?;
    let clinic = clinic.ok_or(StoreError::NotFound)?;
    let id = new_id();
    let mut tx = db.begin().await?;
    let paid =
        expenses::record(&mut tx, &clinic, expenses::ADVANCES, a.amount, "Advance to a staff member", ("advance", Some(&id)), &a.account, at, by).await?;
    let cols = [
        ("user_id", V::T(Some(user_id))),
        ("amount", V::N(Some(a.amount))),
        ("monthly", V::N(Some(a.monthly))),
        ("given_on", V::T(Some(&a.day))),
        ("note", V::T(clean(&a.note))),
        ("expense_id", V::T(Some(&paid))),
        ("given_by", V::T(Some(by))),
    ];
    quiet_insert(&mut tx, "staff_advances", &id, &cols).await?;
    tx.commit().await
}

/// Written by mistake: only while nothing of it was taken back.
pub async fn cancel_advance(db: &Db, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    let q = tx.sql("SELECT user_id, amount, expense_id FROM staff_advances WHERE id = ? AND deleted_at IS NULL");
    let (user, amount, expense): (String, i64, Option<String>) = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    let q = tx.sql("SELECT source_id FROM expenses WHERE id = ?");
    let source: Option<Option<String>> = sqlx::query_scalar(&q).bind(&expense).fetch_optional(&mut *tx.tx).await?;
    if source.flatten().as_deref() != Some(id) {
        return conflict("This came from a salary that was cancelled after it was paid, so it stays");
    }
    let m = money(db).await?;
    let given: i64 = m.advances.get(&user).map(|v| v.iter().map(|a| a.amount).sum()).unwrap_or(0);
    if given - amount < m.back.get(&user).copied().unwrap_or(0) {
        return conflict("Some of it was already taken back from a salary");
    }
    expenses::unrecord(&mut tx, ("advance", id), "Written by mistake").await?;
    quiet_update(&mut tx, "staff_advances", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- the month's salary

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Run {
    pub id: String,
    pub month: String,
    /// draft | approved | paid | cancelled
    pub status: String,
    pub approved_name: Option<String>,
    pub approved_at: Option<i64>,
    pub paid_at: Option<i64>,
    pub cancel_reason: Option<String>,
    #[sqlx(default)]
    pub total: i64,
    #[sqlx(default)]
    pub people: i64,
}

const RUN: &str = "SELECT r.id, r.month, r.status, u.name AS approved_name, r.approved_at, r.paid_at, r.cancel_reason, \
     CAST(COALESCE((SELECT SUM(l.net) FROM payroll_lines l WHERE l.run_id = r.id AND l.deleted_at IS NULL), 0) AS BIGINT) AS total, \
     (SELECT CAST(COUNT(*) AS BIGINT) FROM payroll_lines l WHERE l.run_id = r.id AND l.deleted_at IS NULL) AS people \
     FROM payroll_runs r LEFT JOIN users u ON u.id = r.approved_by WHERE r.deleted_at IS NULL";

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub user_id: String,
    pub name: String,
    pub clinic_id: String,
    pub pay: Pay,
    pub time: Time,
    #[serde(flatten)]
    pub sum: Sum,
    pub adjust_note: Option<String>,
    /// Not needed for the sum, but good to know: waiting in Payouts.
    pub payout: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    #[serde(flatten)]
    pub run: Run,
    pub lines: Vec<Line>,
    /// What has to be done before it can be approved.
    pub problems: Vec<String>,
}

pub async fn runs(db: &Db) -> Result<Vec<Run>> {
    Ok(sqlx::query_as(&format!("{RUN} ORDER BY r.month DESC, r.id DESC LIMIT 60")).fetch_all(db.pool()).await?)
}

/// Begin the salary of a month that is over (or on its last day).
pub async fn begin(db: &Db, month: &str, by: &str, now: i64) -> Result<String> {
    if !month_ok(month) {
        return bad("Pick a month");
    }
    let last = att::month_days(month)?.pop().unwrap_or_default();
    if day_of(now) < last {
        return bad(format!("{} is not over yet. Begin on {} or later.", month_words(month), short_day(&last)));
    }
    let mut tx = db.begin().await?;
    if run_of(&mut tx, month).await?.is_some() {
        return conflict(format!("There is a salary for {} already", month_words(month)));
    }
    let id = new_id();
    insert(&mut tx, "payroll_runs", &id, &[("month", V::T(Some(month))), ("status", V::T(Some("draft"))), ("created_by", V::T(Some(by)))]).await?;
    tx.commit().await?;
    Ok(id)
}

fn time_of(p: &PersonMonth, month_days: i64, from: &str, to: &str) -> Time {
    let mut t = Time { month_days, ..Time::default() };
    let in_it: Vec<&DayInfo> = p.days.iter().filter(|d| d.day.as_str() >= from && d.day.as_str() <= to).collect();
    t.employed_days = in_it.len() as i64;
    for d in in_it {
        t.worked_halves += d.worked_halves;
        t.leave_halves += d.leave_halves;
        // Someone who does not check in is never absent; leave without pay still counts.
        t.unpaid_halves += if p.applies || d.status == Status::Leave { d.unpaid_halves } else { 0 };
        t.worked_min += d.worked_min;
        t.overtime_min += d.overtime_min;
    }
    t
}

type Changes = HashMap<String, (i64, Option<String>)>;

/// Everybody's line worked out from the days and the pay as they are now.
async fn compute(db: &Db, month: &str, changes: &Changes, now: i64) -> Result<(Vec<Line>, Vec<String>)> {
    let days = att::month_days(month)?;
    let (first, last) = (days[0].clone(), days[days.len() - 1].clone());
    let m = money(db).await?;
    let dates: Vec<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT id, joined_on, left_on FROM staff_profiles WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
    let dates: HashMap<String, (Option<String>, Option<String>)> = dates.into_iter().map(|(id, a, b)| (id, (a, b))).collect();
    let waiting: HashMap<String, i64> = {
        let due = super::payouts::due(db, &last).await?;
        let who: Vec<(String, Option<String>)> = sqlx::query_as("SELECT id, user_id FROM practitioners WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
        let who: HashMap<String, String> = who.into_iter().filter_map(|(d, u)| Some((d, u?))).collect();
        due.into_iter().filter_map(|d| Some((who.get(&d.practitioner_id)?.clone(), d.amount))).collect()
    };
    let (mut lines, mut problems) = (vec![], vec![]);
    for p in att::everyone(db, month, now).await? {
        let Some(pay) = m.pay.get(&p.id).and_then(|v| v.iter().find(|x| x.from_month.as_str() <= month)) else { continue };
        let (joined, left) = dates.get(&p.id).cloned().unwrap_or_default();
        let from = joined.unwrap_or_else(|| first.clone()).max(first.clone());
        let to = left.clone().unwrap_or_else(|| last.clone()).min(last.clone());
        if from > to {
            continue;
        }
        if !p.active && left.is_none() {
            problems.push(format!("{} cannot sign in any more. Give their leaving date in the staff record.", p.name));
            continue;
        }
        let Some(clinic_id) = p.clinic.clone() else {
            problems.push(format!("{} is in no clinic", p.name));
            continue;
        };
        let open = p.days.iter().filter(|d| d.day >= from && d.day <= to && matches!(d.status, Status::Review | Status::In)).count();
        if open > 0 {
            problems.push(format!("{}: {open} {} of attendance to review", p.name, if open == 1 { "day" } else { "days" }));
        }
        let time = time_of(&p, days.len() as i64, &from, &to);
        let given: Vec<(i64, i64)> =
            m.advances.get(&p.id).map(|v| v.iter().filter(|a| a.given_on <= last).map(|a| (a.amount, a.monthly)).collect()).unwrap_or_default();
        let advance = advance_due(&given, m.back.get(&p.id).copied().unwrap_or(0));
        let (adjust, adjust_note) = changes.get(&p.id).cloned().unwrap_or_default();
        let sum = work_out(&pay.pay, &time, advance, adjust);
        lines.push(Line {
            payout: waiting.get(&p.id).copied().unwrap_or(0),
            user_id: p.id,
            name: p.name,
            clinic_id,
            pay: pay.pay.clone(),
            time,
            sum,
            adjust_note,
        });
    }
    let asked: i64 = {
        let q = db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM leave_requests WHERE status = 'open' AND from_day <= ? AND to_day >= ? AND deleted_at IS NULL");
        sqlx::query_scalar(&q).bind(&last).bind(&first).fetch_one(db.pool()).await?
    };
    if asked > 0 {
        problems.push(format!("{asked} leave {} in this month to answer", if asked == 1 { "request" } else { "requests" }));
    }
    if lines.is_empty() {
        problems.push("Nobody has a salary for this month yet. Set it under Pay.".into());
    }
    Ok((lines, problems))
}

#[derive(sqlx::FromRow)]
struct Kept {
    user_id: String,
    name: Option<String>,
    clinic_id: String,
    pay: String,
    time: String,
    base: i64,
    overtime: i64,
    allowances: i64,
    deductions: i64,
    advance: i64,
    adjust: i64,
    adjust_note: Option<String>,
    net: i64,
}

async fn kept(db: &Db, run: &str) -> Result<Vec<Line>> {
    let q = db.sql(
        "SELECT l.user_id, u.name, l.clinic_id, l.pay, l.time, l.base, l.overtime, l.allowances, l.deductions, l.advance, l.adjust, l.adjust_note, l.net \
         FROM payroll_lines l LEFT JOIN users u ON u.id = l.user_id WHERE l.run_id = ? AND l.deleted_at IS NULL ORDER BY u.name, l.user_id",
    );
    let rows: Vec<Kept> = sqlx::query_as(&q).bind(run).fetch_all(db.pool()).await?;
    rows.into_iter()
        .map(|k| {
            let (Ok(pay), Ok(time)) = (serde_json::from_str(&k.pay), serde_json::from_str(&k.time)) else { return bad("A salary could not be read") };
            Ok(Line {
                user_id: k.user_id,
                name: k.name.unwrap_or_default(),
                clinic_id: k.clinic_id,
                pay,
                time,
                sum: Sum {
                    base: k.base,
                    overtime: k.overtime,
                    allowances: k.allowances,
                    deductions: k.deductions,
                    advance: k.advance,
                    adjust: k.adjust,
                    net: k.net,
                },
                adjust_note: k.adjust_note,
                payout: 0,
            })
        })
        .collect()
}

fn changes(lines: &[Line]) -> Changes {
    lines.iter().filter(|l| l.sum.adjust != 0).map(|l| (l.user_id.clone(), (l.sum.adjust, l.adjust_note.clone()))).collect()
}

async fn run(db: &Db, id: &str) -> Result<Run> {
    sqlx::query_as(&db.sql(&format!("{RUN} AND r.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

/// While it is a draft, always worked out afresh.
pub async fn page(db: &Db, id: &str, now: i64) -> Result<Page> {
    let mut r = run(db, id).await?;
    let mut lines = kept(db, id).await?;
    let mut problems = vec![];
    if r.status == "draft" {
        (lines, problems) = compute(db, &r.month, &changes(&lines), now).await?;
        (r.total, r.people) = (lines.iter().map(|l| l.sum.net).sum(), lines.len() as i64);
    }
    Ok(Page { run: r, lines, problems })
}

async fn write_line(tx: &mut Tx, run: &str, l: &Line) -> Result<()> {
    let (pay, time) = (serde_json::to_string(&l.pay).unwrap_or_default(), serde_json::to_string(&l.time).unwrap_or_default());
    let s = &l.sum;
    let cols = [
        ("run_id", V::T(Some(run))),
        ("user_id", V::T(Some(&l.user_id))),
        ("clinic_id", V::T(Some(&l.clinic_id))),
        ("pay", V::T(Some(&pay))),
        ("time", V::T(Some(&time))),
        ("base", V::N(Some(s.base))),
        ("overtime", V::N(Some(s.overtime))),
        ("allowances", V::N(Some(s.allowances))),
        ("deductions", V::N(Some(s.deductions))),
        ("advance", V::N(Some(s.advance))),
        ("adjust", V::N(Some(s.adjust))),
        ("adjust_note", V::T(l.adjust_note.as_deref())),
        ("net", V::N(Some(s.net))),
        ("deleted_at", V::N(None)),
    ];
    let id = format!("{run}:{}", l.user_id);
    if exists(tx, "payroll_lines", &id).await? {
        quiet_update(tx, "payroll_lines", &id, &cols).await
    } else {
        quiet_insert(tx, "payroll_lines", &id, &cols).await
    }
}

/// The run held for this change, so two people cannot do two things to it at once.
async fn held(tx: &mut Tx, id: &str, need: &str) -> Result<String> {
    tx.next_number("payroll.hold", "", "").await?;
    let q = tx.sql("SELECT status, month FROM payroll_runs WHERE id = ? AND deleted_at IS NULL");
    let (status, month): (String, String) = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    if status != need {
        return conflict(match status.as_str() {
            "draft" => "Approve it first",
            "approved" => "It is already approved. Cancel it to change something.",
            "paid" => "It is already paid",
            _ => "It was cancelled",
        });
    }
    Ok(month)
}

/// More or less for one person this month, with the reason.
pub async fn adjust(db: &Db, id: &str, user_id: &str, amount: i64, note: &str, now: i64) -> Result<()> {
    let note = note.trim();
    if amount != 0 && note.is_empty() {
        return bad("Say why, for the salary slip");
    }
    if amount.abs() > 10_000_000_000 || note.chars().count() > 120 {
        return bad("Keep the amount and the note shorter");
    }
    let p = page(db, id, now).await?;
    let mut line = p.lines.into_iter().find(|l| l.user_id == user_id).ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    held(&mut tx, id, "draft").await?;
    (line.sum.adjust, line.adjust_note) = (amount, (amount != 0).then(|| note.to_owned()));
    write_line(&mut tx, id, &line).await?;
    tx.commit().await
}

/// `total`: what the person approving saw. If something changed since, they look again.
pub async fn approve(db: &Db, id: &str, by: &str, company_admin: bool, total: i64, now: i64) -> Result<()> {
    let mut tx = db.begin().await?;
    let month = held(&mut tx, id, "draft").await?;
    let (lines, problems) = compute(db, &month, &changes(&kept(db, id).await?), now).await?;
    if let Some(p) = problems.first() {
        return conflict(format!("Not ready yet. {p}"));
    }
    if lines.iter().map(|l| l.sum.net).sum::<i64>() != total {
        return conflict("Attendance or pay changed since you opened this. Look at the new figures, then approve.");
    }
    if !company_admin && lines.iter().any(|l| l.user_id == by) {
        return conflict("Your own salary is in it. A company admin has to approve it.");
    }
    let q = tx.sql("UPDATE payroll_lines SET deleted_at = ? WHERE run_id = ?");
    sqlx::query(&q).bind(now).bind(id).execute(&mut *tx.tx).await?;
    for l in &lines {
        write_line(&mut tx, id, l).await?;
    }
    update(&mut tx, "payroll_runs", id, &[("status", V::T(Some("approved"))), ("approved_by", V::T(Some(by))), ("approved_at", V::N(Some(now)))]).await?;
    att::lock(&mut tx, &month, true).await?;
    tx.commit().await
}

/// The money leaves the account: one expense for each clinic, without names.
pub async fn pay(db: &Db, id: &str, account: &str, day: &str, by: &str, now: i64) -> Result<()> {
    let at = moment(day, now)?;
    let mut tx = db.begin().await?;
    let month = held(&mut tx, id, "approved").await?;
    let lines = kept(db, id).await?;
    let mut clinics: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for l in lines.iter().filter(|l| l.sum.net > 0) {
        let c = clinics.entry(&l.clinic_id).or_default();
        *c = (c.0 + l.sum.net, c.1 + 1);
    }
    for (clinic, (amount, n)) in clinics {
        let note = format!("Salaries, {}, {n} {}", month_words(&month), if n == 1 { "person" } else { "people" });
        expenses::record(&mut tx, clinic, expenses::SALARIES, amount, &note, ("payroll", Some(id)), account, at, by).await?;
    }
    update(&mut tx, "payroll_runs", id, &[("status", V::T(Some("paid"))), ("paid_by", V::T(Some(by))), ("paid_at", V::N(Some(at)))]).await?;
    for l in &lines {
        att::tell(&mut tx, &l.user_id, &l.clinic_id, "salary.slip", "Your salary slip is ready", month_words(&month)).await?;
    }
    tx.commit().await
}

/// Take the whole run back, so the month opens again. Money already paid stays with the people as an advance, taken
/// back from their next salary.
pub async fn cancel(db: &Db, id: &str, reason: &str, by: &str) -> Result<()> {
    let reason = reason.trim();
    let mut tx = db.begin().await?;
    tx.next_number("payroll.hold", "", "").await?;
    let q = tx.sql("SELECT status, month FROM payroll_runs WHERE id = ? AND deleted_at IS NULL");
    let (status, month): (String, String) = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    if status == "cancelled" {
        return conflict("It is already cancelled");
    }
    if status != "draft" && reason.is_empty() {
        return bad("Say why");
    }
    let q = tx.sql("SELECT MAX(month) FROM payroll_runs WHERE status IN ('approved', 'paid') AND deleted_at IS NULL");
    let newest: Option<String> = sqlx::query_scalar(&q).fetch_one(&mut *tx.tx).await?;
    if let Some(n) = newest.filter(|n| status != "draft" && *n > month) {
        return conflict(format!("Cancel the salary for {} first", month_words(&n)));
    }
    if status == "paid" {
        type Paid = (String, String, i64, i64, String);
        let q = tx.sql("SELECT clinic_id, payment_account_id, spent_at, amount, spent_by FROM expenses WHERE source = 'payroll' AND source_id = ? AND status = 'paid' AND deleted_at IS NULL");
        let paid: Vec<Paid> = sqlx::query_as(&q).bind(id).fetch_all(&mut *tx.tx).await?;
        expenses::unrecord(&mut tx, ("payroll", id), reason).await?;
        let lines = kept(db, id).await?;
        for (clinic, account, at, amount, spent_by) in paid {
            let note = format!("Paid as salaries for {}, which was cancelled", month_words(&month));
            let e = expenses::record(&mut tx, &clinic, expenses::ADVANCES, amount, &note, ("advance", Some(id)), &account, at, &spent_by).await?;
            for l in lines.iter().filter(|l| l.clinic_id == clinic && l.sum.net > 0) {
                let (day, note) = (day_of(at), format!("Paid as salary for {}", month_words(&month)));
                let cols = [
                    ("user_id", V::T(Some(l.user_id.as_str()))),
                    ("amount", V::N(Some(l.sum.net))),
                    ("monthly", V::N(Some(l.sum.net))),
                    ("given_on", V::T(Some(&day))),
                    ("note", V::T(Some(&note))),
                    ("expense_id", V::T(Some(&e))),
                    ("given_by", V::T(Some(by))),
                ];
                quiet_insert(&mut tx, "staff_advances", &new_id(), &cols).await?;
            }
        }
    }
    update(&mut tx, "payroll_runs", id, &[("status", V::T(Some("cancelled"))), ("cancel_reason", V::T(Some(reason)))]).await?;
    if status != "draft" {
        att::lock(&mut tx, &month, false).await?;
    }
    tx.commit().await
}

// ---------------------------------------------------------------- the salary slip

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Slip {
    pub run_id: String,
    pub month: String,
    pub net: i64,
    pub paid_at: Option<i64>,
}

/// One's own, once paid.
pub async fn my_slips(db: &Db, user_id: &str) -> Result<Vec<Slip>> {
    let q = db.sql(
        "SELECT r.id AS run_id, r.month, l.net, r.paid_at FROM payroll_lines l JOIN payroll_runs r ON r.id = l.run_id \
         WHERE l.user_id = ? AND r.status = 'paid' AND l.deleted_at IS NULL ORDER BY r.month DESC LIMIT 24",
    );
    Ok(sqlx::query_as(&q).bind(user_id).fetch_all(db.pool()).await?)
}

/// The PDF and its name. `own`: the person asks for theirs, so it must be paid.
pub async fn slip(db: &Db, run_id: &str, user_id: &str, own: bool) -> Result<(String, Vec<u8>)> {
    let r = run(db, run_id).await?;
    if r.status != "paid" && (own || r.status != "approved") {
        return Err(StoreError::NotFound);
    }
    let l = kept(db, run_id).await?.into_iter().find(|l| l.user_id == user_id).ok_or(StoreError::NotFound)?;
    let clinic: (String, Option<String>) =
        sqlx::query_as(&db.sql("SELECT name, address FROM clinics WHERE id = ?")).bind(&l.clinic_id).fetch_optional(db.pool()).await?.unwrap_or_default();
    let q = db.sql("SELECT designation, joined_on, left_on, address, emergency_contact, bank_hint FROM staff_profiles WHERE id = ? AND deleted_at IS NULL");
    let profile: Profile = sqlx::query_as(&q).bind(user_id).fetch_optional(db.pool()).await?.unwrap_or_default();
    let month = month_words(&r.month);
    Ok((format!("Salary slip, {}, {month}.pdf", l.name), slip_pdf(&clinic.0, &super::clinical::address_line(clinic.1), &month, &l, &profile, r.paid_at)))
}

/// Letters the PDF's fonts do not have become "?": a slip with one of them is better than none.
fn plain(s: &str) -> String {
    s.chars().map(|c| if encode(&c.to_string()).is_ok() { c } else { '?' }).collect()
}

fn slip_pdf(clinic: &str, address: &str, month: &str, l: &Line, p: &Profile, paid_at: Option<i64>) -> Vec<u8> {
    use clinicflow_domain::pdf::{MARGIN, WIDTH};
    let (left, right) = (MARGIN, WIDTH - MARGIN);
    let mut d = Pdf::new(&format!("Salary slip, {}, {month}", l.name));
    d.block(left, 14.0, true, right - left, &plain(clinic));
    d.block(left, 8.5, false, right - left, &plain(address));
    d.y += 6.0;
    d.rule();
    d.y += 8.0;
    d.text_right(right, 10.0, true, month);
    d.block(left, 12.0, true, (right - left) * 0.65, &format!("Salary slip: {}", plain(&l.name)));
    if let Some(x) = &p.designation {
        d.block(left, 9.0, false, right - left, &plain(x));
    }
    let t = &l.time;
    let per = match l.pay.per {
        Per::Month => format!("{} a month", rs(l.pay.amount)),
        Per::Day => format!("{} a day", rs(l.pay.amount)),
        Per::Hour => format!("{} an hour", rs(l.pay.amount)),
    };
    let days = match l.pay.per {
        Per::Month => format!(
            "{} of {} days paid, {} without pay",
            halves_text((2 * t.employed_days - t.unpaid_halves).max(0)),
            t.month_days,
            halves_text(t.unpaid_halves)
        ),
        Per::Day => format!("{} days worked, {} days of paid leave", halves_text(t.worked_halves), halves_text(t.leave_halves)),
        Per::Hour => format!("{} hours {} minutes worked", t.worked_min / 60, t.worked_min % 60),
    };
    d.block(left, 9.0, false, right - left, &format!("{per}. {days}."));
    d.y += 8.0;
    d.rule();
    d.y += 8.0;
    let mut row = |what: &str, amount: i64, bold: bool| {
        let lines = wrap(&plain(what), 10.0, bold, right - left - 110.0);
        d.room(lines.len() as f32 * 14.0 + 4.0);
        d.text_right(right, 10.0, bold, &rs(amount));
        for x in lines {
            d.text(left, 10.0, bold, &x);
            d.y += 14.0;
        }
        d.y += 3.0;
    };
    row("Salary for the days paid", l.sum.base, false);
    if l.sum.overtime != 0 {
        row(&format!("Overtime, {} h {} min", t.overtime_min / 60, t.overtime_min % 60), l.sum.overtime, false);
    }
    if l.sum.allowances != 0 {
        l.pay.allowances.iter().for_each(|a| row(&a.name, a.amount, false));
    }
    if l.sum.adjust != 0 {
        row(l.adjust_note.as_deref().unwrap_or("Change"), l.sum.adjust, false);
    }
    // Deductions that stopped at what there was are shown as one line.
    if l.sum.deductions == l.pay.deductions.iter().map(|x| x.amount).sum::<i64>() {
        l.pay.deductions.iter().for_each(|x| row(&x.name, -x.amount, false));
    } else if l.sum.deductions != 0 {
        row("Deductions", -l.sum.deductions, false);
    }
    if l.sum.advance != 0 {
        row("Advance taken back", -l.sum.advance, false);
    }
    row("To pay", l.sum.net, true);
    d.y += 4.0;
    d.rule();
    d.y += 8.0;
    if let Some(at) = paid_at {
        let into = p.bank_hint.as_ref().map(|b| format!(" ({b})")).unwrap_or_default();
        d.block(left, 9.0, false, right - left, &plain(&format!("Paid on {} {}{into}", short_day(&day_of(at)), &day_of(at)[..4])));
    }
    d.finish()
}

/// The PDF's fonts have no rupee sign.
fn rs(p: i64) -> String {
    Paise(p).to_string().replace('₹', "Rs ")
}
