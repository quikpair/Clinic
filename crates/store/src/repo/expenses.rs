//! Money the clinic pays (doc 14): rent, electricity, repairs… paid now or to pay later, monthly bills made by
//! themselves, large ones approved first. Petty cash from the drawer ([`super::cash::spend`]) shows in the same list.
//! Only rows with status `paid` are money: every sum counts those alone.

use super::lab::{V, insert, update};
use super::notifications::notify_clinic;
use super::patient_record::{PatientDocument, StoredFile};
use super::{accounts, cash};
use crate::db::{Tx, day_ms, now_ms};
use crate::{Db, Result, StoreError, day_of, today};
use clinicflow_domain::roles::Role;
use clinicflow_domain::{Paise, new_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DAY: i64 = 86_400_000;
const CATEGORIES: &str = "expenses.categories";
const LIMIT: &str = "expenses.approve_above";
const USUAL: [&str; 15] = [
    "Rent",
    "Electricity",
    "Water",
    "Internet and phone",
    "Consumables",
    "Lab reagents",
    "Film and contrast",
    "Repairs and AMC",
    "Cleaning",
    "Printing",
    "Marketing",
    "Software",
    "Bank charges",
    "Tea and snacks",
    "Other",
];
/// Written by the salary run only.
pub const SALARIES: &str = "Salaries";
pub const ADVANCES: &str = "Staff advances";

fn clean(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Who asks, and what they may see and decide.
#[derive(Debug, Clone)]
pub struct Who {
    pub id: String,
    /// `None`: every clinic.
    pub clinics: Option<Vec<String>>,
    pub approver: bool,
}

impl Who {
    fn sees(&self, clinic: &str) -> bool {
        self.clinics.as_ref().is_none_or(|c| c.iter().any(|x| x == clinic))
    }
}

pub async fn categories(tx: &mut Tx) -> Result<Vec<String>> {
    let own: Option<Vec<String>> = tx.setting(CATEGORIES).await?.and_then(|s| serde_json::from_str(&s).ok());
    Ok(own.unwrap_or_else(|| USUAL.iter().map(|s| s.to_string()).collect()))
}

pub async fn set_categories(tx: &mut Tx, list: &[String]) -> Result<()> {
    let mut out: Vec<&str> = vec![];
    for c in list.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
        if c.chars().count() > 40 {
            return Err(StoreError::Invalid("Keep a category's name within 40 letters".into()));
        }
        if !out.iter().any(|o| o.eq_ignore_ascii_case(c)) {
            out.push(c);
        }
    }
    if out.is_empty() {
        return Err(StoreError::Invalid("Keep at least one category".into()));
    }
    tx.set_setting(CATEGORIES, &serde_json::to_string(&out).unwrap_or_default()).await
}

/// Paise above which an administrator approves first; 0: never.
pub async fn limit(tx: &mut Tx) -> Result<i64> {
    Ok(tx.setting(LIMIT).await?.and_then(|s| s.parse().ok()).unwrap_or(0))
}

pub async fn set_limit(tx: &mut Tx, paise: i64) -> Result<()> {
    if paise < 0 {
        return Err(StoreError::Invalid("The amount cannot be below zero".into()));
    }
    tx.set_setting(LIMIT, &paise.to_string()).await
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Expense {
    pub id: String,
    pub clinic_id: String,
    pub clinic_name: Option<String>,
    pub category: String,
    pub paid_to: Option<String>,
    pub amount: i64,
    pub gst_amount: Option<i64>,
    pub note: Option<String>,
    pub bill_no: Option<String>,
    pub bill_day: Option<String>,
    pub due_day: Option<String>,
    /// to_approve | to_pay | paid | cancelled
    pub status: String,
    /// drawer | manual | recurring | payroll | advance
    pub source: String,
    pub source_id: Option<String>,
    pub payment_account_id: Option<String>,
    pub cash_shift_id: Option<String>,
    pub spent_at: i64,
    pub by_name: Option<String>,
    pub cancel_reason: Option<String>,
    pub document_id: Option<String>,
}

const ROW: &str = "SELECT e.id, e.clinic_id, c.name AS clinic_name, e.category, e.paid_to, e.amount, e.gst_amount, e.note, e.bill_no, e.bill_day, e.due_day, e.status, e.source, \
     e.source_id, e.payment_account_id, e.cash_shift_id, e.spent_at, u.name AS by_name, e.cancel_reason, e.document_id \
     FROM expenses e LEFT JOIN clinics c ON c.id = e.clinic_id LEFT JOIN users u ON u.id = e.spent_by WHERE e.deleted_at IS NULL";

async fn row(tx: &mut Tx, who: &Who, id: &str) -> Result<Expense> {
    let q = tx.sql(&format!("{ROW} AND e.id = ?"));
    let e: Option<Expense> = sqlx::query_as(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
    e.filter(|e| who.sees(&e.clinic_id)).ok_or(StoreError::NotFound)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Asked {
    pub from: String,
    pub to: String,
    pub clinic: String,
    /// "" (all), open (to approve or to pay), paid, cancelled
    pub status: String,
    pub category: String,
    pub q: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Sum {
    pub name: String,
    pub amount: i64,
    /// The same number of days just before.
    pub before: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Board {
    pub rows: Vec<Expense>,
    pub spent: i64,
    pub before: i64,
    pub to_pay: i64,
    pub overdue: i64,
    pub to_approve: i64,
    pub by_category: Vec<Sum>,
    /// Paid to, and what they are still owed.
    pub owed: Vec<Sum>,
}

/// What was paid between two days, and every bill still open whenever it came.
pub async fn board(db: &Db, who: &Who, a: &Asked) -> Result<Board> {
    let (from, to) = (day_ms(&a.from), day_ms(&a.to) + DAY);
    if from == 0 || to <= from {
        return Err(StoreError::Invalid("Pick the days".into()));
    }
    let before = from - (to - from);
    let q = db.sql(&format!("{ROW} AND (e.status IN ('to_approve', 'to_pay') OR (e.spent_at >= ? AND e.spent_at < ?)) ORDER BY e.spent_at DESC, e.id DESC"));
    let all: Vec<Expense> = sqlx::query_as(&q).bind(before).bind(to).fetch_all(db.pool()).await?;
    let mine = |e: &Expense| who.sees(&e.clinic_id) && (a.clinic.is_empty() || a.clinic == e.clinic_id);
    let (mut b, day) = (Board::default(), today());
    let (mut kinds, mut owed) = (BTreeMap::<String, (i64, i64)>::new(), BTreeMap::<String, i64>::new());
    let find = a.q.trim().to_lowercase();
    for e in all.into_iter().filter(mine) {
        let now = e.spent_at >= from;
        match e.status.as_str() {
            "paid" => {
                let k = kinds.entry(e.category.clone()).or_default();
                if now {
                    (b.spent, k.0) = (b.spent + e.amount, k.0 + e.amount);
                } else {
                    (b.before, k.1) = (b.before + e.amount, k.1 + e.amount);
                }
            }
            "to_pay" => {
                b.to_pay += e.amount;
                if e.due_day.as_deref().is_some_and(|d| d < day.as_str()) {
                    b.overdue += e.amount;
                }
                *owed.entry(e.paid_to.clone().unwrap_or_else(|| "Not named".into())).or_default() += e.amount;
            }
            "to_approve" => b.to_approve += e.amount,
            _ => {}
        }
        let open = ["to_approve", "to_pay"].contains(&e.status.as_str());
        let shown = match a.status.as_str() {
            "open" => open,
            "" => e.status != "cancelled" && (open || now),
            s => e.status == s && now,
        };
        let has = |s: &Option<String>| s.as_deref().is_some_and(|s| s.to_lowercase().contains(&find));
        let found = find.is_empty() || e.category.to_lowercase().contains(&find) || has(&e.paid_to) || has(&e.note) || has(&e.bill_no);
        if shown && found && (a.category.is_empty() || a.category == e.category) {
            b.rows.push(e);
        }
    }
    b.rows.sort_by_key(|e| if e.status == "to_approve" { 0 } else { i32::from(e.status != "to_pay") + 1 });
    b.by_category = kinds.into_iter().map(|(name, (amount, before))| Sum { name, amount, before }).collect();
    b.by_category.sort_by_key(|s| std::cmp::Reverse((s.amount, s.before)));
    b.owed = owed.into_iter().map(|(name, amount)| Sum { name, amount, before: 0 }).collect();
    b.owed.sort_by_key(|s| std::cmp::Reverse(s.amount));
    Ok(b)
}

/// Names money was paid to before, to choose from.
pub async fn payees(db: &Db) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT DISTINCT paid_to FROM expenses WHERE paid_to IS NOT NULL AND deleted_at IS NULL ORDER BY paid_to")
        .fetch_all(db.pool())
        .await?)
}

/// Where the money comes from: an account's id, or `drawer` for the person's own open drawer.
#[derive(Debug, Clone, Deserialize)]
pub struct Pay {
    pub account: String,
    #[serde(default)]
    pub day: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ExpenseIn {
    pub clinic_id: String,
    pub category: String,
    pub paid_to: Option<String>,
    pub amount: i64,
    pub gst_amount: Option<i64>,
    pub note: Option<String>,
    pub bill_no: Option<String>,
    pub bill_day: Option<String>,
    /// Paid now; otherwise it is to pay by `due_day`.
    pub pay: Option<Pay>,
    pub due_day: Option<String>,
}

fn check(e: &ExpenseIn, who: &Who, kinds: &[String]) -> Result<()> {
    let say = |s: &str| Err(StoreError::Invalid(s.into()));
    if e.clinic_id.is_empty() || !who.sees(&e.clinic_id) {
        return say("Choose the clinic");
    }
    if !kinds.contains(&e.category) {
        return say("Choose what it was for");
    }
    if e.amount <= 0 {
        return say("Give the amount");
    }
    if e.gst_amount.is_some_and(|g| g < 0 || g >= e.amount) {
        return say("GST is a part of the amount");
    }
    for d in [&e.bill_day, &e.due_day] {
        if clean(d).is_some_and(|d| day_ms(d) == 0) {
            return say("Pick the day");
        }
    }
    if clean(&e.bill_day).is_some_and(|d| d > today().as_str()) {
        return say("The bill's date cannot be after today");
    }
    Ok(())
}

/// The account, the drawer if it is one, and when.
async fn source_of(tx: &mut Tx, p: &Pay, clinic: &str, amount: i64, user: &str) -> Result<(String, Option<String>, i64)> {
    let now = now_ms();
    let day = clean(&p.day).map(str::to_owned).unwrap_or_else(today);
    let start = day_ms(&day);
    if start == 0 || start > now {
        return Err(StoreError::Invalid("Pick the day it was paid, not later than today".into()));
    }
    let at = if day == today() { now } else { start + DAY / 2 };
    if p.account == "drawer" {
        if day != today() {
            return Err(StoreError::Invalid("Cash from your drawer is paid today".into()));
        }
        let shift = cash::take_out(tx, user, clinic, amount).await?;
        return Ok((accounts::account_for(tx, "cash").await?, Some(shift), at));
    }
    if !accounts::all(tx).await?.iter().any(|a| a.id == p.account && a.is_active == 1) {
        return Err(StoreError::Invalid("Choose where the money comes from".into()));
    }
    Ok((p.account.clone(), None, at))
}

async fn tell_approvers(tx: &mut Tx, clinic: &str, except: &str, category: &str, amount: i64) -> Result<()> {
    let body = format!("{category}, {}", Paise(amount));
    notify_clinic(tx, &[Role::CompanyAdmin, Role::ClinicAdmin], clinic, Some(except), "expense.approve", "Expense to approve", &body, "/expenses").await
}

pub async fn add(tx: &mut Tx, who: &Who, e: &ExpenseIn) -> Result<Expense> {
    let kinds = categories(tx).await?;
    check(e, who, &kinds)?;
    let above = limit(tx).await?;
    let asks = above > 0 && e.amount > above && !who.approver;
    let (status, account, shift, at) = match &e.pay {
        Some(_) if asks => return Err(StoreError::Conflict(format!("Above {} an administrator approves first. Save it as a bill to pay.", Paise(above)))),
        Some(p) => {
            let (account, shift, at) = source_of(tx, p, &e.clinic_id, e.amount, &who.id).await?;
            ("paid", Some(account), shift, at)
        }
        None => (if asks { "to_approve" } else { "to_pay" }, None, None, clean(&e.bill_day).map(|d| day_ms(d) + DAY / 2).unwrap_or_else(now_ms).min(now_ms())),
    };
    let id = new_id();
    insert(
        tx,
        "expenses",
        &id,
        &[
            ("clinic_id", V::T(Some(&e.clinic_id))),
            ("category", V::T(Some(&e.category))),
            ("paid_to", V::T(clean(&e.paid_to))),
            ("amount", V::N(Some(e.amount))),
            ("gst_amount", V::N(e.gst_amount)),
            ("note", V::T(clean(&e.note))),
            ("bill_no", V::T(clean(&e.bill_no))),
            ("bill_day", V::T(clean(&e.bill_day))),
            ("due_day", V::T(if status == "paid" { None } else { clean(&e.due_day) })),
            ("status", V::T(Some(status))),
            ("source", V::T(Some("manual"))),
            ("payment_account_id", V::T(account.as_deref())),
            ("cash_shift_id", V::T(shift.as_deref())),
            ("spent_by", V::T(Some(&who.id))),
            ("spent_at", V::N(Some(at))),
        ],
    )
    .await?;
    if asks {
        tell_approvers(tx, &e.clinic_id, &who.id, &e.category, e.amount).await?;
    }
    row(tx, who, &id).await
}

/// Correct what was written. The amount and clinic of something paid stay: cancel it and write it again.
pub async fn change(tx: &mut Tx, who: &Who, id: &str, e: &ExpenseIn) -> Result<Expense> {
    let old = row(tx, who, id).await?;
    if old.status == "cancelled" || !["manual", "recurring"].contains(&old.source.as_str()) {
        return Err(StoreError::Conflict("This one cannot be changed here".into()));
    }
    let mut kinds = categories(tx).await?;
    kinds.push(old.category.clone());
    check(e, who, &kinds)?;
    let paid = old.status == "paid";
    if paid && (e.amount != old.amount || e.clinic_id != old.clinic_id) {
        return Err(StoreError::Conflict("It is already paid. Cancel it and write it again.".into()));
    }
    let above = limit(tx).await?;
    // An approved bill that grows waits for approval again.
    let asks = !paid && above > 0 && e.amount > above && !who.approver && (old.status == "to_approve" || e.amount > old.amount);
    let mut cols = vec![
        ("clinic_id", V::T(Some(e.clinic_id.as_str()))),
        ("category", V::T(Some(&e.category))),
        ("paid_to", V::T(clean(&e.paid_to))),
        ("amount", V::N(Some(e.amount))),
        ("gst_amount", V::N(e.gst_amount)),
        ("note", V::T(clean(&e.note))),
        ("bill_no", V::T(clean(&e.bill_no))),
        ("bill_day", V::T(clean(&e.bill_day))),
    ];
    if !paid {
        cols.push(("due_day", V::T(clean(&e.due_day))));
        cols.push(("status", V::T(Some(if asks { "to_approve" } else { "to_pay" }))));
    }
    update(tx, "expenses", id, &cols).await?;
    if asks && old.status != "to_approve" {
        tell_approvers(tx, &e.clinic_id, &who.id, &e.category, e.amount).await?;
    }
    row(tx, who, id).await
}

/// An administrator lets it be paid, or refuses it with a reason.
pub async fn decide(tx: &mut Tx, who: &Who, id: &str, yes: bool, reason: &str) -> Result<()> {
    let e = row(tx, who, id).await?;
    if !who.approver {
        return Err(StoreError::Conflict("An administrator approves this".into()));
    }
    if e.status != "to_approve" {
        return Err(StoreError::Conflict("This was already decided".into()));
    }
    let reason = reason.trim();
    if !yes && reason.is_empty() {
        return Err(StoreError::Invalid("Say why not".into()));
    }
    let status = if yes { "to_pay" } else { "cancelled" };
    let why = if yes { None } else { Some(reason) };
    update(tx, "expenses", id, &[("status", V::T(Some(status))), ("decided_by", V::T(Some(&who.id))), ("cancel_reason", V::T(why))]).await
}

pub async fn pay(tx: &mut Tx, who: &Who, id: &str, p: &Pay) -> Result<()> {
    let e = row(tx, who, id).await?;
    match e.status.as_str() {
        "to_pay" => {}
        "to_approve" => return Err(StoreError::Conflict("An administrator approves this first".into())),
        _ => return Err(StoreError::Conflict("This is already closed".into())),
    }
    let (account, shift, at) = source_of(tx, p, &e.clinic_id, e.amount, &who.id).await?;
    let cols = [
        ("status", V::T(Some("paid"))),
        ("payment_account_id", V::T(Some(account.as_str()))),
        ("cash_shift_id", V::T(shift.as_deref())),
        ("spent_by", V::T(Some(who.id.as_str()))),
        ("spent_at", V::N(Some(at))),
    ];
    update(tx, "expenses", id, &cols).await
}

/// Written by mistake, or a bill that is not paid after all. Money already paid needs an administrator.
pub async fn cancel(tx: &mut Tx, who: &Who, id: &str, reason: &str) -> Result<()> {
    let e = row(tx, who, id).await?;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why".into()));
    }
    match (e.status.as_str(), e.source.as_str()) {
        ("cancelled", _) => return Err(StoreError::Conflict("It is already cancelled".into())),
        (_, "payroll" | "advance") => return Err(StoreError::Conflict("Salaries and advances are changed under Staff, Salary".into())),
        (_, "drawer") => return Err(StoreError::Conflict("Petty cash belongs to a drawer. Correct it when the drawer is closed.".into())),
        ("paid", _) if !who.approver => return Err(StoreError::Conflict("It is already paid. An administrator can cancel it.".into())),
        _ => {}
    }
    if e.status == "paid"
        && let Some(shift) = &e.cash_shift_id
    {
        let q = tx.sql("SELECT status FROM cash_shifts WHERE id = ?");
        let open: Option<String> = sqlx::query_scalar(&q).bind(shift).fetch_optional(&mut *tx.tx).await?;
        if open.as_deref() != Some("open") {
            return Err(StoreError::Conflict("The drawer it was paid from is closed and counted".into()));
        }
    }
    update(tx, "expenses", id, &[("status", V::T(Some("cancelled"))), ("cancel_reason", V::T(Some(reason))), ("decided_by", V::T(Some(&who.id)))]).await
}

/// Money the salary module pays: already decided there. Returns its id.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record(
    tx: &mut Tx,
    clinic: &str,
    category: &str,
    amount: i64,
    note: &str,
    source: (&str, Option<&str>),
    account: &str,
    at: i64,
    by: &str,
) -> Result<String> {
    if !accounts::all(tx).await?.iter().any(|a| a.id == account && a.is_active == 1) {
        return Err(StoreError::Invalid("Choose where the money comes from".into()));
    }
    let id = new_id();
    let cols = [
        ("clinic_id", V::T(Some(clinic))),
        ("category", V::T(Some(category))),
        ("amount", V::N(Some(amount))),
        ("note", V::T(Some(note))),
        ("status", V::T(Some("paid"))),
        ("source", V::T(Some(source.0))),
        ("source_id", V::T(source.1)),
        ("payment_account_id", V::T(Some(account))),
        ("spent_by", V::T(Some(by))),
        ("spent_at", V::N(Some(at))),
    ];
    insert(tx, "expenses", &id, &cols).await?;
    Ok(id)
}

pub(crate) async fn unrecord(tx: &mut Tx, source: (&str, &str), reason: &str) -> Result<()> {
    let q = tx.sql("SELECT id FROM expenses WHERE source = ? AND source_id = ? AND status = 'paid' AND deleted_at IS NULL");
    let ids: Vec<String> = sqlx::query_scalar(&q).bind(source.0).bind(source.1).fetch_all(&mut *tx.tx).await?;
    for id in ids {
        update(tx, "expenses", &id, &[("status", V::T(Some("cancelled"))), ("cancel_reason", V::T(Some(reason)))]).await?;
    }
    Ok(())
}

/// Rent written down as an account move becomes an expense; the move stops counting in the same step.
pub async fn from_move(tx: &mut Tx, who: &Who, move_id: &str, clinic: &str, category: &str) -> Result<String> {
    if !who.approver {
        return Err(StoreError::Conflict("An administrator does this".into()));
    }
    type Out = (Option<String>, Option<String>, i64, Option<String>, Option<String>, i64);
    let q = tx.sql("SELECT from_account_id, to_account_id, amount, note, reference, moved_at FROM account_moves WHERE id = ? AND cancelled_at IS NULL AND deleted_at IS NULL");
    let (from, to, amount, note, reference, at): Out = sqlx::query_as(&q).bind(move_id).fetch_optional(&mut *tx.tx).await?.ok_or(StoreError::NotFound)?;
    let (Some(from), None) = (from, to) else { return Err(StoreError::Invalid("Only money that left the clinic is an expense".into())) };
    let e = ExpenseIn { clinic_id: clinic.into(), category: category.into(), amount, ..Default::default() };
    let kinds = categories(tx).await?;
    check(&e, who, &kinds)?;
    accounts::cancel_move(tx, move_id).await?;
    let note = [note, reference].into_iter().flatten().collect::<Vec<_>>().join(", ");
    let id = record(tx, clinic, category, amount, &note, ("manual", None), &from, at, &who.id).await?;
    Ok(id)
}

// ---------- the photo of the bill ----------

/// The photo's document, for a link to open it.
pub async fn photo(db: &Db, who: &Who, id: &str) -> Result<(PatientDocument, String)> {
    type Kept = (String, String, String, String, String, String, String);
    let q = db.sql("SELECT e.clinic_id, d.id, d.disk, d.node, d.path, d.mime, d.original_name FROM expenses e JOIN documents d ON d.id = e.document_id WHERE e.id = ? AND e.deleted_at IS NULL");
    let k: Option<Kept> = sqlx::query_as(&q).bind(id).fetch_optional(db.pool()).await?;
    let (_, document_id, disk, node, path, mime, title) = k.filter(|k| who.sees(&k.0)).ok_or(StoreError::NotFound)?;
    Ok((PatientDocument { document_id, disk, node, mime, title, ..Default::default() }, path))
}

pub async fn set_photo(tx: &mut Tx, who: &Who, id: &str, f: &StoredFile) -> Result<()> {
    let e = row(tx, who, id).await?;
    let cols = [
        ("clinic_id", V::T(Some(e.clinic_id.as_str()))),
        ("disk", V::T(Some(&f.disk))),
        ("node", V::T(Some(&f.node))),
        ("path", V::T(Some(&f.path))),
        ("original_name", V::T(Some(&f.original_name))),
        ("mime", V::T(Some(&f.mime))),
        ("size", V::N(Some(f.size))),
        ("checksum", V::T(Some(&f.checksum))),
        ("classification", V::T(Some("administrative"))),
        ("uploaded_by", V::T(Some(&who.id))),
        ("created_at", V::N(Some(now_ms()))),
    ];
    insert(tx, "documents", &f.id, &cols).await?;
    update(tx, "expenses", id, &[("document_id", V::T(Some(&f.id)))]).await
}

// ---------- monthly bills ----------

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Monthly {
    pub id: String,
    pub clinic_id: String,
    pub clinic_name: Option<String>,
    pub category: String,
    pub paid_to: Option<String>,
    pub amount: i64,
    pub gst_amount: Option<i64>,
    pub note: Option<String>,
    pub due_date: i64,
    pub from_month: String,
    pub is_active: i64,
}

const MONTHLY: &str = "SELECT r.id, r.clinic_id, c.name AS clinic_name, r.category, r.paid_to, r.amount, r.gst_amount, r.note, r.due_date, r.from_month, r.is_active \
     FROM recurring_expenses r LEFT JOIN clinics c ON c.id = r.clinic_id WHERE r.deleted_at IS NULL";

pub async fn monthly(db: &Db, who: &Who) -> Result<Vec<Monthly>> {
    let all: Vec<Monthly> = sqlx::query_as(&format!("{MONTHLY} ORDER BY r.is_active DESC, r.category, r.id")).fetch_all(db.pool()).await?;
    Ok(all.into_iter().filter(|m| who.sees(&m.clinic_id)).collect())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MonthlyIn {
    pub id: Option<String>,
    pub clinic_id: String,
    pub category: String,
    pub paid_to: Option<String>,
    pub amount: i64,
    pub gst_amount: Option<i64>,
    pub note: Option<String>,
    pub due_date: i64,
    pub is_active: bool,
}

/// Rent, internet, AMC: from this month on, a bill to pay is made each month. A change counts from the next bill made.
pub async fn save_monthly(tx: &mut Tx, who: &Who, m: &MonthlyIn) -> Result<String> {
    let kinds = categories(tx).await?;
    let e = ExpenseIn { clinic_id: m.clinic_id.clone(), category: m.category.clone(), amount: m.amount, gst_amount: m.gst_amount, ..Default::default() };
    check(&e, who, &kinds)?;
    if !(1..=28).contains(&m.due_date) {
        return Err(StoreError::Invalid("Choose the day of the month to pay by, 1 to 28".into()));
    }
    let above = limit(tx).await?;
    if above > 0 && m.amount > above && !who.approver {
        return Err(StoreError::Conflict(format!("Above {} an administrator sets up a monthly bill", Paise(above))));
    }
    let month = today()[..7].to_owned();
    let mut cols = vec![
        ("clinic_id", V::T(Some(m.clinic_id.as_str()))),
        ("category", V::T(Some(&m.category))),
        ("paid_to", V::T(clean(&m.paid_to))),
        ("amount", V::N(Some(m.amount))),
        ("gst_amount", V::N(m.gst_amount)),
        ("note", V::T(clean(&m.note))),
        ("due_date", V::N(Some(m.due_date))),
        ("is_active", V::N(Some(m.is_active.into()))),
        ("from_month", V::T(Some(&month))),
    ];
    let id = match &m.id {
        Some(id) => {
            let q = tx.sql("SELECT clinic_id FROM recurring_expenses WHERE id = ? AND deleted_at IS NULL");
            let clinic: Option<String> = sqlx::query_scalar(&q).bind(id).fetch_optional(&mut *tx.tx).await?;
            clinic.filter(|c| who.sees(c)).ok_or(StoreError::NotFound)?;
            update(tx, "recurring_expenses", id, &cols).await?;
            id.clone()
        }
        None => {
            let id = new_id();
            cols.push(("created_by", V::T(Some(&who.id))));
            insert(tx, "recurring_expenses", &id, &cols).await?;
            id
        }
    };
    make_monthly(tx, &today()).await?;
    Ok(id)
}

fn next_month(m: &str) -> String {
    let (y, n): (i64, i64) = (m[..4].parse().unwrap_or(0), m[5..7].parse().unwrap_or(1));
    if n == 12 { format!("{:04}-01", y + 1) } else { format!("{y:04}-{:02}", n + 1) }
}

/// Make this month's bills, and those of months the server was off (a year at most). A bill's id is the monthly
/// bill and the month, so it is made once, whoever makes it, and one that was cancelled does not come back.
async fn make_monthly(tx: &mut Tx, day: &str) -> Result<usize> {
    let list: Vec<(Monthly, String)> = {
        let rows: Vec<Monthly> = sqlx::query_as(&format!("{MONTHLY} AND r.is_active = 1")).fetch_all(&mut *tx.tx).await?;
        let by: Vec<(String, String)> = sqlx::query_as("SELECT id, created_by FROM recurring_expenses").fetch_all(&mut *tx.tx).await?;
        let by: BTreeMap<String, String> = by.into_iter().collect();
        rows.into_iter().map(|m| (m.clone(), by.get(&m.id).cloned().unwrap_or_default())).collect()
    };
    let (this, oldest) = (&day[..7], day_of(day_ms(day) - 335 * DAY)[..7].to_owned());
    let mut made = 0;
    for (m, by) in list {
        let mut month = m.from_month.clone().max(oldest.clone());
        while month.as_str() <= this {
            let id = format!("{}:{month}", m.id);
            let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM expenses WHERE id = ?");
            let there: i64 = sqlx::query_scalar(&q).bind(&id).fetch_one(&mut *tx.tx).await?;
            if there == 0 {
                let due = format!("{month}-{:02}", m.due_date);
                let cols = [
                    ("clinic_id", V::T(Some(m.clinic_id.as_str()))),
                    ("category", V::T(Some(&m.category))),
                    ("paid_to", V::T(m.paid_to.as_deref())),
                    ("amount", V::N(Some(m.amount))),
                    ("gst_amount", V::N(m.gst_amount)),
                    ("note", V::T(m.note.as_deref())),
                    ("due_day", V::T(Some(&due))),
                    ("status", V::T(Some("to_pay"))),
                    ("source", V::T(Some("recurring"))),
                    ("source_id", V::T(Some(&m.id))),
                    ("spent_by", V::T(Some(&by))),
                    ("spent_at", V::N(Some(day_ms(&format!("{month}-01")).min(now_ms())))),
                ];
                insert(tx, "expenses", &id, &cols).await?;
                made += 1;
            }
            month = next_month(&month);
        }
    }
    Ok(made)
}

/// The worker's turn: this month's bills, and a word to the admins on the day bills fall due.
pub async fn sweep(db: &Db, now: i64) -> Result<usize> {
    let day = day_of(now);
    let mut tx = db.begin().await?;
    let made = make_monthly(&mut tx, &day).await?;
    const TOLD: &str = "expenses.told";
    if tx.setting(TOLD).await?.as_deref() != Some(&day) && now - day_ms(&day) >= 9 * 3_600_000 {
        let q = tx.sql("SELECT clinic_id, CAST(COUNT(*) AS BIGINT), CAST(SUM(amount) AS BIGINT) FROM expenses WHERE status = 'to_pay' AND due_day = ? AND deleted_at IS NULL GROUP BY clinic_id");
        let due: Vec<(String, i64, i64)> = sqlx::query_as(&q).bind(&day).fetch_all(&mut *tx.tx).await?;
        for (clinic, n, sum) in due {
            let body = format!("{n} {}, {}", if n == 1 { "bill" } else { "bills" }, Paise(sum));
            notify_clinic(
                &mut tx,
                &[Role::CompanyAdmin, Role::ClinicAdmin, Role::Accountant],
                &clinic,
                None,
                "expense.due",
                "Bills to pay today",
                &body,
                "/expenses",
            )
            .await?;
        }
        tx.set_setting(TOLD, &day).await?;
    }
    tx.commit().await?;
    Ok(made)
}

#[cfg(test)]
mod tests {
    #[test]
    fn months() {
        assert_eq!(super::next_month("2026-12"), "2027-01");
        assert_eq!(super::next_month("2026-09"), "2026-10");
    }
}
