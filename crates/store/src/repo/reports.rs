//! Reports (today's analytics and billing reports; mock-up reports.html, port step 9a). Visits are by visit day with
//! cancelled ones left out; billed is every bill that is not a draft or void, by visit day; received is payments less
//! refunds by the day the money moved. Waiting times are medians.

use super::bills::module_label;
use super::feedback::average;
use super::patients::shown_name;
use crate::{Db, Result, StoreError, day_ms, day_of, today};
use clinicflow_domain::Paise;
use clinicflow_domain::booking::add_days;
use clinicflow_domain::lab::days_between;
use clinicflow_domain::report::{Cell, Kind, Table, median};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

const DAY: i64 = 86_400_000;
/// Where a movement `m` happened, down to the clinic.
const PLACE: &str = "inventory_locations o ON o.id = m.location_id JOIN warehouses w ON w.id = o.warehouse_id";
const BILLED: &str = "i.status NOT IN ('draft', 'void') AND i.deleted_at IS NULL";

/// The clinics a user's roles reach: `None` is every clinic.
pub async fn clinics_of(db: &Db, user_id: &str) -> Result<Option<Vec<String>>> {
    let roles: Vec<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT clinic_id FROM user_roles WHERE user_id = ? AND deleted_at IS NULL")).bind(user_id).fetch_all(db.pool()).await?;
    if !roles.is_empty() {
        return Ok(roles.into_iter().collect());
    }
    // An older account with only its main role: its own clinic, or every one.
    let own: Option<Option<String>> = sqlx::query_scalar(&db.sql("SELECT clinic_id FROM users WHERE id = ?")).bind(user_id).fetch_optional(db.pool()).await?;
    Ok(own.ok_or(StoreError::NotFound)?.map(|c| vec![c]))
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ClinicName {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    /// "All clinics" may be picked.
    pub all: bool,
    pub clinics: Vec<ClinicName>,
}

/// The clinics to choose from.
pub async fn clinics(db: &Db, allowed: &Option<Vec<String>>) -> Result<Choice> {
    let all: Vec<ClinicName> = sqlx::query_as("SELECT id, name FROM clinics WHERE deleted_at IS NULL ORDER BY name").fetch_all(db.pool()).await?;
    let clinics = all.into_iter().filter(|c| allowed.as_ref().is_none_or(|a| a.contains(&c.id))).collect();
    Ok(Choice { all: allowed.is_none(), clinics })
}

#[derive(Debug, Clone)]
pub struct Period {
    pub from: String,
    pub to: String,
    pub clinic: Option<String>,
}

impl Period {
    /// `clinic` must be one the user may see; someone tied to clinics gets their first when none is picked.
    pub fn new(from: &str, to: &str, clinic: Option<&str>, allowed: &Option<Vec<String>>) -> Result<Period> {
        let days = days_between(from, to).filter(|_| from.len() == 10 && to.len() == 10).ok_or_else(|| StoreError::Invalid("Choose the dates".into()))?;
        if !(0..366).contains(&days) {
            return Err(StoreError::Invalid(if days < 0 { "The first day is after the last" } else { "Choose at most one year" }.into()));
        }
        let clinic = match (clinic.filter(|c| !c.is_empty()), allowed) {
            (Some(c), Some(a)) if !a.iter().any(|x| x == c) => return Err(StoreError::NotFound),
            (Some(c), _) => Some(c.to_owned()),
            (None, Some(a)) => Some(a.first().ok_or(StoreError::NotFound)?.clone()),
            (None, None) => None,
        };
        Ok(Period { from: from.into(), to: to.into(), clinic })
    }

    /// The equally long period just before.
    pub fn before(&self) -> Period {
        let n = days_between(&self.from, &self.to).unwrap_or(0) + 1;
        let back = |d: &str| add_days(d, -n).unwrap_or_else(|| d.into());
        Period { from: back(&self.from), to: back(&self.to), clinic: self.clinic.clone() }
    }

    fn ms(&self) -> (i64, i64) {
        (day_ms(&self.from), day_ms(&self.to) + DAY)
    }
}

/// A query over the period: `sql` ends its WHERE with `from`, `to`, then the clinic twice.
macro_rules! ask {
    ($db:expr, $p:expr, $sql:expr, $a:expr, $b:expr) => {
        sqlx::query_as(&$db.sql(&$sql)).bind($a).bind($b).bind(&$p.clinic).bind(&$p.clinic).fetch_all($db.pool()).await?
    };
}

/// Minutes from arrival to the doctor; a span over 12 hours is a forgotten click, not a wait.
fn wait(arrived: Option<i64>, started: Option<i64>) -> Option<i64> {
    let ms = started? - arrived?;
    (0..12 * 3_600_000).contains(&ms).then_some(ms / 60_000)
}

mod more;

/// practitioner, day, arrived, started
type VisitRow = (Option<String>, String, Option<i64>, Option<i64>);

struct Raw {
    visits: Vec<VisitRow>,
    /// practitioner, status
    bookings: Vec<(String, String)>,
    /// when, amount (refunds negative)
    money: Vec<(i64, i64)>,
}

async fn raw(db: &Db, p: &Period) -> Result<Raw> {
    let (a, b) = p.ms();
    let visits = ask!(
        db,
        p,
        "SELECT practitioner_id, visit_date, arrived_at, started_at FROM encounters WHERE status <> 'cancelled' AND deleted_at IS NULL \
         AND visit_date >= ? AND visit_date <= ? AND (? IS NULL OR clinic_id = ?)",
        &p.from,
        &p.to
    );
    let bookings = ask!(
        db,
        p,
        "SELECT practitioner_id, status FROM appointments WHERE status NOT IN ('cancelled', 'rescheduled') AND deleted_at IS NULL \
         AND starts_at >= ? AND starts_at <= ? AND (? IS NULL OR clinic_id = ?)",
        format!("{}T00:00", p.from),
        format!("{}T23:59", p.to)
    );
    let mut money: Vec<(i64, i64)> = ask!(
        db,
        p,
        "SELECT paid_at, amount FROM payments WHERE status = 'completed' AND deleted_at IS NULL AND paid_at >= ? AND paid_at < ? AND (? IS NULL OR clinic_id = ?)",
        a,
        b
    );
    let back: Vec<(i64, i64)> = ask!(
        db,
        p,
        "SELECT refunded_at, -amount FROM refunds WHERE deleted_at IS NULL AND refunded_at >= ? AND refunded_at < ? AND (? IS NULL OR clinic_id = ?)",
        a,
        b
    );
    money.extend(back);
    Ok(Raw { visits, bookings, money })
}

fn percent(part: i64, of: i64) -> Option<i64> {
    (of > 0).then(|| (part * 100 + of / 2) / of)
}

#[derive(Debug, Clone, Serialize)]
pub struct Figure {
    pub label: &'static str,
    pub kind: Kind,
    pub value: Option<i64>,
    pub before: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DayRow {
    pub day: String,
    pub visits: i64,
    pub received: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub from: String,
    pub to: String,
    pub before_from: String,
    pub before_to: String,
    pub figures: Vec<Figure>,
    pub days: Vec<DayRow>,
}

async fn figures(db: &Db, p: &Period, r: &Raw) -> Result<Vec<(&'static str, Kind, Option<i64>)>> {
    let (a, b) = p.ms();
    let new: Vec<(i64,)> = ask!(
        db,
        p,
        "SELECT CAST(COUNT(*) AS BIGINT) FROM patients WHERE deleted_at IS NULL AND created_at >= ? AND created_at < ? AND (? IS NULL OR registered_clinic_id = ?)",
        a,
        b
    );
    let bills: Vec<(i64,)> = ask!(
        db,
        p,
        format!(
            "SELECT CAST(COALESCE(SUM(i.total), 0) AS BIGINT) FROM invoices i WHERE {BILLED} AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?)"
        ),
        &p.from,
        &p.to
    );
    let missed = r.bookings.iter().filter(|b| b.1 == "no_show").count() as i64;
    Ok(vec![
        ("Visits", Kind::Number, Some(r.visits.len() as i64)),
        ("New patients", Kind::Number, new.first().map(|n| n.0)),
        ("Bookings", Kind::Number, Some(r.bookings.len() as i64)),
        ("No-shows", Kind::Percent, percent(missed, r.bookings.len() as i64)),
        ("Usual wait for the doctor", Kind::Minutes, median(r.visits.iter().filter_map(|v| wait(v.2, v.3)).collect())),
        ("Billed", Kind::Money, bills.first().map(|n| n.0)),
        ("Received, less refunds", Kind::Money, Some(r.money.iter().map(|m| m.1).sum())),
    ])
}

fn by_day(p: &Period, r: &Raw) -> Vec<DayRow> {
    let mut days: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for v in &r.visits {
        days.entry(v.1.clone()).or_default().0 += 1;
    }
    for (at, amount) in &r.money {
        days.entry(day_of(*at)).or_default().1 += amount;
    }
    // Quiet days count too, but not days still to come.
    let last = p.to.clone().min(today());
    let n = days_between(&p.from, &last).unwrap_or(-1);
    (0..=n)
        .filter_map(|i| add_days(&p.from, i))
        .map(|day| {
            let (visits, received) = days.get(&day).copied().unwrap_or_default();
            DayRow { day, visits, received }
        })
        .collect()
}

pub async fn summary(db: &Db, p: &Period) -> Result<Summary> {
    let b = p.before();
    let (now, then) = (raw(db, p).await?, raw(db, &b).await?);
    let (x, y) = (figures(db, p, &now).await?, figures(db, &b, &then).await?);
    Ok(Summary {
        from: p.from.clone(),
        to: p.to.clone(),
        days: by_day(p, &now),
        figures: x.into_iter().zip(y).map(|((label, kind, value), (_, _, before))| Figure { label, kind, value, before }).collect(),
        before_from: b.from,
        before_to: b.to,
    })
}

/// One of the tables in `clinicflow_domain::report::REPORTS`; attendance comes from `attendance::report`.
pub async fn table(db: &Db, kind: &str, p: &Period) -> Result<Table> {
    match kind {
        "days" => days(db, p).await,
        "doctors" => doctors(db, p).await,
        "flow" => flow(db, p).await,
        "hours" => hours(db, p).await,
        "services" => services(db, p).await,
        "gst" => gst(db, p).await,
        "discounts" => discounts(db, p).await,
        "medicines" => medicines(db, p).await,
        "purchases" => purchases(db, p).await,
        "returns" => returns(db, p).await,
        "corrections" => corrections(db, p).await,
        "suppliers" => suppliers(db, p).await,
        "feedback" => feedback(db, p).await,
        "patients" => more::patients(db, p).await,
        "groups" => more::groups(db, p).await,
        "areas" => more::areas(db, p).await,
        "diagnoses" => more::diagnoses(db, p).await,
        "bookings" => more::bookings(db, p).await,
        "lab" => more::lab(db, p).await,
        "scans" => more::scans(db, p).await,
        "stock" => more::batches(db, p).await,
        "reorder" => more::reorder(db, p).await,
        "medicine_profit" => more::medicine_profit(db, p).await,
        "h1" => more::h1(db, p).await,
        "expenses" => more::expenses(db, p).await,
        "profit" => more::profit(db, p).await,
        "work" => more::work(db, p).await,
        _ => Err(StoreError::NotFound),
    }
}

async fn days(db: &Db, p: &Period) -> Result<Table> {
    let rows = by_day(p, &raw(db, p).await?).into_iter().map(|d| vec![d.day.into(), d.visits.into(), d.received.into()]).collect();
    Ok(Table::new(
        &[("Day", Kind::Day), ("Visits", Kind::Number), ("Received", Kind::Money)],
        rows,
        "Received is payments less refunds, by the day the money moved.",
    )
    .with_totals())
}

#[derive(Default)]
struct Doctor {
    visits: i64,
    waits: Vec<i64>,
    bookings: i64,
    missed: i64,
    billed: i64,
    /// Sum of ratings, how many.
    rated: (i64, i64),
}

async fn doctors(db: &Db, p: &Period) -> Result<Table> {
    let r = raw(db, p).await?;
    let mut all: BTreeMap<String, Doctor> = BTreeMap::new();
    for (id, _, arrived, started) in r.visits {
        let d = all.entry(id.unwrap_or_default()).or_default();
        d.visits += 1;
        d.waits.extend(wait(arrived, started));
    }
    for (id, status) in r.bookings {
        let d = all.entry(id).or_default();
        d.bookings += 1;
        d.missed += i64::from(status == "no_show");
    }
    let billed: Vec<(String, i64)> = ask!(
        db,
        p,
        format!(
            "SELECT l.practitioner_id, CAST(SUM(l.total) AS BIGINT) FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id WHERE {BILLED} AND l.deleted_at IS NULL \
             AND l.practitioner_id IS NOT NULL AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) GROUP BY l.practitioner_id"
        ),
        &p.from,
        &p.to
    );
    for (id, amount) in billed {
        all.entry(id).or_default().billed = amount;
    }
    let (a, b) = p.ms();
    let rated: Vec<(String, i64, i64)> = ask!(
        db,
        p,
        "SELECT practitioner_id, CAST(SUM(rating) AS BIGINT), CAST(COUNT(*) AS BIGINT) FROM visit_feedback WHERE practitioner_id IS NOT NULL AND deleted_at IS NULL \
         AND created_at >= ? AND created_at < ? AND (? IS NULL OR clinic_id = ?) GROUP BY practitioner_id",
        a,
        b
    );
    for (id, sum, n) in rated {
        all.entry(id).or_default().rated = (sum, n);
    }
    let names: Vec<(String, String)> = sqlx::query_as("SELECT id, name FROM practitioners").fetch_all(db.pool()).await?;
    let name = |id: &str| names.iter().find(|n| n.0 == id).map(|n| n.1.clone()).unwrap_or_else(|| "No doctor".into());
    let mut rows: Vec<(i64, Vec<Cell>)> = all
        .into_iter()
        .map(|(id, d)| {
            (
                d.visits,
                vec![
                    name(&id).into(),
                    d.visits.into(),
                    median(d.waits).into(),
                    d.bookings.into(),
                    percent(d.missed, d.bookings).into(),
                    d.billed.into(),
                    average(d.rated.0, d.rated.1).into(),
                ],
            )
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    let columns = [
        ("Doctor", Kind::Text),
        ("Visits", Kind::Number),
        ("Usual wait", Kind::Minutes),
        ("Bookings", Kind::Number),
        ("No-shows", Kind::Percent),
        ("Billed", Kind::Money),
        ("Patients' rating", Kind::Text),
    ];
    Ok(Table::new(&columns, rows.into_iter().map(|r| r.1).collect(), "Billed is the bill lines in the doctor's name, GST included. Refunds are not taken off.")
        .with_totals())
}

/// How long each step of a visit took: the middle visit, nine in ten, and the longest. A span over 12 hours is left
/// out, as is a step a visit did not have.
async fn flow(db: &Db, p: &Period) -> Result<Table> {
    // arrived, vitals, started, ended, paid, given
    type Row = (Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT e.arrived_at, v.at, e.started_at, e.ended_at, m.at, g.at FROM encounters e \
         LEFT JOIN (SELECT encounter_id, MIN(effective_at) AS at FROM observations WHERE deleted_at IS NULL GROUP BY encounter_id) v ON v.encounter_id = e.id \
         LEFT JOIN (SELECT i.encounter_id, MAX(y.paid_at) AS at FROM invoices i JOIN payment_allocations a ON a.invoice_id = i.id AND a.deleted_at IS NULL \
            JOIN payments y ON y.id = a.payment_id AND y.deleted_at IS NULL WHERE i.source_module <> 'pharmacy' AND i.status NOT IN ('draft', 'void') AND i.deleted_at IS NULL \
            GROUP BY i.encounter_id) m ON m.encounter_id = e.id \
         LEFT JOIN (SELECT encounter_id, MIN(dispensed_at) AS at FROM pharmacy_orders WHERE deleted_at IS NULL GROUP BY encounter_id) g ON g.encounter_id = e.id \
         WHERE e.status <> 'cancelled' AND e.deleted_at IS NULL AND e.visit_date >= ? AND e.visit_date <= ? AND (? IS NULL OR e.clinic_id = ?)",
        &p.from,
        &p.to
    );
    let step = |label: &str, span: fn(&Row) -> Option<i64>| {
        let mut all: Vec<i64> = rows.iter().filter_map(span).collect();
        all.sort_unstable();
        let nine = (all.len() * 9).div_ceil(10).checked_sub(1).and_then(|i| all.get(i).copied());
        let (n, longest) = (all.len() as i64, all.last().copied());
        (n > 0).then(|| vec![label.to_string().into(), n.into(), median(all).into(), nine.into(), longest.into()])
    };
    let steps = [
        step("Check-in to vitals", |r| wait(r.0, r.1)),
        step("Check-in to doctor", |r| wait(r.0, r.2)),
        step("With the doctor", |r| wait(r.2, r.3)),
        step("Doctor to payment", |r| wait(r.3, r.4)),
        step("Doctor to medicines given", |r| wait(r.3, r.5)),
        step("Whole visit", |r| wait(r.0, r.3.and(r.3.max(r.4).max(r.5)))),
    ];
    let columns =
        [("Step", Kind::Text), ("Visits", Kind::Number), ("Usual time", Kind::Minutes), ("9 in 10 within", Kind::Minutes), ("Longest", Kind::Minutes)];
    let note = "Usual time is the middle visit: half were quicker, half slower. A bill paid before the doctor has no time from doctor to payment. \
                The whole visit ends with the doctor, the payment or the medicines, whichever was last.";
    Ok(Table::new(&columns, steps.into_iter().flatten().collect(), note))
}

/// When patients come: each weekday and hour, with the usual wait for the doctor (today's heatmap).
async fn hours(db: &Db, p: &Period) -> Result<Table> {
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    let rows: Vec<(i64, Option<i64>)> = ask!(
        db,
        p,
        "SELECT arrived_at, started_at FROM encounters WHERE arrived_at IS NOT NULL AND status <> 'cancelled' AND deleted_at IS NULL \
         AND visit_date >= ? AND visit_date <= ? AND (? IS NULL OR clinic_id = ?)",
        &p.from,
        &p.to
    );
    let mut cells = std::collections::BTreeMap::<(usize, i64), (i64, Vec<i64>)>::new();
    for (arrived, started) in rows {
        // Clock time in India; 1 January 1970 was a Thursday.
        let hour = (arrived + 19_800_000).div_euclid(3_600_000);
        let cell = cells.entry(((hour.div_euclid(24) + 3).rem_euclid(7) as usize, hour.rem_euclid(24))).or_default();
        cell.0 += 1;
        cell.1.extend(wait(Some(arrived), started));
    }
    let clock = |h: i64| format!("{} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h % 24 < 12 { "am" } else { "pm" });
    let time = |h: i64| format!("{} to {}", clock(h), clock(h + 1));
    // The earliest of equals.
    let top = cells.iter().rev().max_by_key(|c| c.1.0).map(|((d, h), c)| format!("Most patients: {}, {} ({}). ", DAYS[*d], time(*h), c.0)).unwrap_or_default();
    let rows = cells.into_iter().map(|((d, h), (n, waits))| vec![DAYS[d].to_string().into(), time(h).into(), n.into(), median(waits).into()]).collect();
    let columns = [("Day", Kind::Text), ("Checked in", Kind::Text), ("Patients", Kind::Number), ("Usual wait", Kind::Minutes)];
    Ok(Table::new(&columns, rows, &format!("{top}All weeks of the period together. Usual wait is from check-in to the doctor.")))
}

/// Every rating of the period, newest first, with the average in the note.
async fn feedback(db: &Db, p: &Period) -> Result<Table> {
    type Row = (i64, String, String, Option<String>, i64, Option<String>);
    let (a, b) = p.ms();
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT f.created_at, pt.full_name, pt.mrn, d.name, f.rating, f.comment FROM visit_feedback f JOIN patients pt ON pt.id = f.patient_id \
         LEFT JOIN practitioners d ON d.id = f.practitioner_id WHERE f.deleted_at IS NULL AND f.created_at >= ? AND f.created_at < ? \
         AND (? IS NULL OR f.clinic_id = ?) ORDER BY f.created_at DESC",
        a,
        b
    );
    let note = average(rows.iter().map(|r| r.4).sum(), rows.len() as i64).map(|a| format!("Average {a}. Each visit can be rated once.")).unwrap_or_default();
    let rows = rows
        .into_iter()
        .map(|(at, name, mrn, doctor, rating, comment)| {
            vec![day_of(at).into(), shown_name(&name).into(), mrn.into(), doctor.into(), rating.into(), comment.into()]
        })
        .collect();
    let columns =
        [("Rated on", Kind::Day), ("Patient", Kind::Text), ("Number", Kind::Text), ("Doctor", Kind::Text), ("Stars", Kind::Number), ("Comment", Kind::Text)];
    Ok(Table::new(&columns, rows, &note))
}

async fn services(db: &Db, p: &Period) -> Result<Table> {
    let rows: Vec<(String, String, i64, i64, i64)> = ask!(
        db,
        p,
        format!(
            "SELECT COALESCE(s.name, l.description), i.source_module, CAST(SUM(l.quantity) AS BIGINT), CAST(SUM(l.discount) AS BIGINT), CAST(SUM(l.total) AS BIGINT) \
             FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id LEFT JOIN services s ON s.id = l.service_id WHERE {BILLED} AND l.deleted_at IS NULL \
             AND l.medicine_id IS NULL AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) \
             GROUP BY COALESCE(s.name, l.description), i.source_module ORDER BY 5 DESC, 1"
        ),
        &p.from,
        &p.to
    );
    let rows =
        rows.into_iter().map(|(name, module, n, off, total)| vec![name.into(), module_label(&module).into(), n.into(), off.into(), total.into()]).collect();
    let columns = [("Service", Kind::Text), ("Billed at", Kind::Text), ("Count", Kind::Number), ("Discount", Kind::Money), ("Amount", Kind::Money)];
    Ok(Table::new(&columns, rows, "Amounts include GST, after discount. Medicines are in their own report.").with_totals())
}

async fn gst(db: &Db, p: &Period) -> Result<Table> {
    let rows: Vec<(String, i64, i64, i64)> = ask!(
        db,
        p,
        format!(
            "SELECT i.source_module, l.tax_rate, CAST(SUM(l.total) AS BIGINT), CAST(SUM(l.tax_amount) AS BIGINT) FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id \
             WHERE {BILLED} AND l.deleted_at IS NULL AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) \
             GROUP BY i.source_module, l.tax_rate ORDER BY i.source_module, l.tax_rate"
        ),
        &p.from,
        &p.to
    );
    let rows = rows
        .into_iter()
        .map(|(module, rate, total, tax)| {
            let central = tax / 2;
            vec![module_label(&module).into(), rate.into(), (total - tax).into(), central.into(), (tax - central).into(), tax.into(), total.into()]
        })
        .collect();
    let columns = [
        ("Billed at", Kind::Text),
        ("GST rate", Kind::Percent),
        ("Before GST", Kind::Money),
        ("CGST", Kind::Money),
        ("SGST", Kind::Money),
        ("GST", Kind::Money),
        ("Total", Kind::Money),
    ];
    let note = "By visit day, before each bill is rounded to the rupee. Medicine returns are taken off; other refunds are not.";
    Ok(Table::new(&columns, rows, note).with_totals())
}

async fn discounts(db: &Db, p: &Period) -> Result<Table> {
    type Row = (String, Option<String>, Option<String>, i64, i64, Option<String>, Option<String>);
    let rows: Vec<Row> = ask!(
        db,
        p,
        format!(
            "SELECT i.visit_date, i.invoice_no, pt.full_name, i.discount_total, i.total, i.discount_reason, u.name FROM invoices i \
             LEFT JOIN patients pt ON pt.id = i.patient_id LEFT JOIN users u ON u.id = i.created_by WHERE {BILLED} AND i.discount_total > 0 \
             AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) ORDER BY i.visit_date DESC, i.invoice_no DESC"
        ),
        &p.from,
        &p.to
    );
    let rows = rows
        .into_iter()
        .map(|(day, no, patient, off, total, why, by)| {
            let patient = patient.map(|n| shown_name(&n)).unwrap_or_else(|| "Walk-in".into());
            vec![day.into(), no.into(), patient.into(), off.into(), total.into(), why.into(), by.into()]
        })
        .collect();
    let columns = [
        ("Day", Kind::Day),
        ("Bill", Kind::Text),
        ("Patient", Kind::Text),
        ("Discount", Kind::Money),
        ("Bill total", Kind::Money),
        ("Reason", Kind::Text),
        ("Made by", Kind::Text),
    ];
    Ok(Table::new(&columns, rows, "Every bill with a discount.").with_totals())
}

async fn medicines(db: &Db, p: &Period) -> Result<Table> {
    let sold: Vec<(String, i64, i64)> = ask!(
        db,
        p,
        format!(
            "SELECT l.medicine_id, CAST(SUM(l.quantity) AS BIGINT), CAST(SUM(l.total) AS BIGINT) FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id \
             WHERE {BILLED} AND l.deleted_at IS NULL AND l.medicine_id IS NOT NULL AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) \
             GROUP BY l.medicine_id"
        ),
        &p.from,
        &p.to
    );
    let stock: Vec<(String, String, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT m.id, m.name, CAST(COALESCE(SUM(k.qty_available), 0) AS BIGINT), CAST(COALESCE(SUM(k.qty_available * k.purchase_price), 0) AS BIGINT) FROM medicines m \
         LEFT JOIN (SELECT s.medicine_id, s.qty_available, b.purchase_price FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
            JOIN inventory_locations o ON o.id = s.location_id JOIN warehouses w ON w.id = o.warehouse_id \
            WHERE s.deleted_at IS NULL AND (? IS NULL OR w.clinic_id = ?)) k ON k.medicine_id = m.id \
         WHERE m.deleted_at IS NULL GROUP BY m.id, m.name",
    ))
    .bind(&p.clinic)
    .bind(&p.clinic)
    .fetch_all(db.pool())
    .await?;
    let mut rows: Vec<(i64, i64, Vec<Cell>)> = stock
        .into_iter()
        .filter_map(|(id, name, shelf, cost)| {
            let (units, amount) = sold.iter().find(|s| s.0 == id).map(|s| (s.1, s.2)).unwrap_or_default();
            (units != 0 || shelf > 0).then(|| (units, cost, vec![name.into(), units.into(), amount.into(), shelf.into(), cost.into()]))
        })
        .collect();
    // Most sold first; among those not sold, the most money tied up first.
    rows.sort_by_key(|r| std::cmp::Reverse((r.0, r.1)));
    let columns = [
        ("Medicine", Kind::Text),
        ("Units sold", Kind::Number),
        ("Sold for", Kind::Money),
        ("On shelf now", Kind::Number),
        ("Shelf value at cost", Kind::Money),
    ];
    Ok(Table::new(&columns, rows.into_iter().map(|r| r.2).collect(), "Returns are taken off. Medicines at the bottom did not sell in this period.")
        .with_totals())
}

async fn purchases(db: &Db, p: &Period) -> Result<Table> {
    type Row = (String, Option<String>, String, String, i64, i64, i64);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT g.bill_date, s.name, g.bill_no, g.receipt_no, g.subtotal, g.tax_total, g.total FROM goods_receipts g LEFT JOIN suppliers s ON s.id = g.supplier_id \
         WHERE g.deleted_at IS NULL AND g.bill_date >= ? AND g.bill_date <= ? AND (? IS NULL OR g.clinic_id = ?) ORDER BY g.bill_date DESC, g.receipt_no DESC",
        &p.from,
        &p.to
    );
    let rows = rows.into_iter().map(|(day, who, bill, receipt, sub, tax, total)| {
        (day.clone(), vec![day.into(), who.into(), bill.into(), receipt.into(), sub.into(), tax.into(), total.into()])
    });
    // Sent back: the account has the total; the units that left the stock give the part before GST.
    type Back = (String, Option<String>, Option<String>, i64, i64);
    let back: Vec<Back> = ask!(
        db,
        p,
        format!(
            "SELECT e.entry_date, s.name, e.reference_no, e.amount, \
             CAST((SELECT COALESCE(SUM(m.quantity * b.purchase_price), 0) FROM stock_movements m JOIN stock_batches b ON b.id = m.batch_id WHERE m.reference_id = e.reference_id) AS BIGINT) \
             FROM supplier_ledger_entries e LEFT JOIN suppliers s ON s.id = e.supplier_id WHERE e.kind = 'return' AND e.deleted_at IS NULL AND e.entry_date >= ? AND e.entry_date <= ? \
             AND (? IS NULL OR EXISTS (SELECT 1 FROM stock_movements m JOIN {PLACE} WHERE m.reference_id = e.reference_id AND w.clinic_id = ?)) ORDER BY e.entry_date DESC"
        ),
        &p.from,
        &p.to
    );
    let back = back.into_iter().map(|(day, who, note, total, sub)| {
        (day.clone(), vec![day.into(), who.into(), note.into(), "Sent back".to_string().into(), sub.into(), (total - sub).into(), total.into()])
    });
    let mut rows: Vec<(String, Vec<Cell>)> = rows.chain(back).collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let rows = rows.into_iter().map(|r| r.1).collect();
    let columns = [
        ("Bill date", Kind::Day),
        ("Supplier", Kind::Text),
        ("Their bill", Kind::Text),
        ("Receipt", Kind::Text),
        ("Before GST", Kind::Money),
        ("GST", Kind::Money),
        ("Total", Kind::Money),
    ];
    Ok(Table::new(&columns, rows, "Goods received, by the date on the supplier's bill, less goods sent back.").with_totals())
}

/// Medicines customers brought back.
async fn returns(db: &Db, p: &Period) -> Result<Table> {
    type Row = (i64, String, Option<String>, Option<String>, i64, i64, i64, String);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT r.returned_at, r.return_no, s.sale_no, md.name, l.quantity, l.to_shelf, l.amount, r.reason FROM sale_return_items l JOIN sale_returns r ON r.id = l.return_id \
         LEFT JOIN sales s ON s.id = r.sale_id LEFT JOIN medicines md ON md.id = l.medicine_id \
         WHERE r.deleted_at IS NULL AND l.deleted_at IS NULL AND r.returned_at >= ? AND r.returned_at < ? AND (? IS NULL OR r.clinic_id = ?) ORDER BY r.returned_at DESC, md.name",
        day_ms(&p.from),
        day_ms(&p.to) + DAY
    );
    let rows = rows
        .into_iter()
        .map(|(at, no, sale, name, units, shelf, amount, why)| {
            let went = if shelf == 1 { "Back on the shelf" } else { "Set aside as damaged" };
            vec![day_of(at).into(), no.into(), sale.into(), name.into(), units.into(), went.to_string().into(), amount.into(), why.into()]
        })
        .collect();
    let columns = [
        ("Day", Kind::Day),
        ("Return", Kind::Text),
        ("Sale", Kind::Text),
        ("Medicine", Kind::Text),
        ("Units", Kind::Number),
        ("Went", Kind::Text),
        ("Amount", Kind::Money),
        ("Reason", Kind::Text),
    ];
    Ok(Table::new(&columns, rows, "Medicines customers brought back.").with_totals())
}

/// Counts put right and medicines thrown away, one line for each correction.
async fn corrections(db: &Db, p: &Period) -> Result<Table> {
    type Row = (i64, Option<String>, Option<String>, Option<String>, i64, i64, Option<String>, Option<String>);
    // Moving units from the shelf to damaged writes two movements; the shelf's one stands for both.
    let rows: Vec<Row> = ask!(
        db,
        p,
        format!(
            "SELECT m.created_at, md.name, b.batch_no, m.reference_type, m.quantity, COALESCE(b.purchase_price, 0), m.reason, u.name FROM stock_movements m JOIN {PLACE} \
             LEFT JOIN medicines md ON md.id = m.medicine_id LEFT JOIN stock_batches b ON b.id = m.batch_id LEFT JOIN users u ON u.id = m.user_id \
             WHERE m.type IN ('adjustment', 'expiry') AND (m.bucket = 'available' OR m.reference_type = 'write_off') AND m.deleted_at IS NULL \
             AND m.created_at >= ? AND m.created_at < ? AND (? IS NULL OR w.clinic_id = ?) ORDER BY m.created_at DESC, m.id DESC"
        ),
        day_ms(&p.from),
        day_ms(&p.to) + DAY
    );
    let rows = rows
        .into_iter()
        .map(|(at, name, batch, action, units, cost, why, by)| {
            // Damaged and set-aside units are still in the store: they are lost when they are thrown away.
            let (what, lost) = match action.as_deref() {
                Some("expired") => ("Expired, thrown away", true),
                Some("write_off") => ("Damaged, thrown away", true),
                Some("damage") => ("Found damaged", false),
                Some("quarantine") => ("Set aside", false),
                Some("release") => ("Back on the shelf", false),
                _ => ("Counted", true),
            };
            let lost = if lost { -units * cost } else { 0 };
            vec![day_of(at).into(), name.into(), batch.into(), what.to_string().into(), units.into(), lost.into(), why.into(), by.into()]
        })
        .collect();
    let columns = [
        ("Day", Kind::Day),
        ("Medicine", Kind::Text),
        ("Batch", Kind::Text),
        ("What happened", Kind::Text),
        ("Units", Kind::Number),
        ("Lost at cost", Kind::Money),
        ("Why", Kind::Text),
        ("By", Kind::Text),
    ];
    let note = "A count that found more units than expected lowers the loss. Damaged units count as lost when they are thrown away.";
    let mut t = Table::new(&columns, rows, note).with_totals();
    // Units moved and units lost do not add up to anything.
    if let Some(units) = t.totals.get_mut(4) {
        *units = Cell::Text(String::new());
    }
    Ok(t)
}

/// What is owed to each supplier on the last day of the period, by the age of the bills not paid yet.
async fn suppliers(db: &Db, p: &Period) -> Result<Table> {
    let rows: Vec<(String, String, i64, String)> = sqlx::query_as(&db.sql(
        "SELECT s.id, s.name, e.amount, e.entry_date FROM supplier_ledger_entries e JOIN suppliers s ON s.id = e.supplier_id \
         WHERE e.deleted_at IS NULL AND e.entry_date <= ? ORDER BY s.name, s.id, e.entry_date, e.created_at",
    ))
    .bind(&p.to)
    .fetch_all(db.pool())
    .await?;
    let mut by: BTreeMap<(String, String), Vec<(i64, String)>> = BTreeMap::new();
    for (id, name, amount, day) in rows {
        by.entry((name, id)).or_default().push((amount, day));
    }
    let rows = by
        .into_iter()
        .filter_map(|((name, _), entries)| {
            let owed: i64 = entries.iter().map(|e| e.0).sum();
            let ages = super::stock::age(entries.iter().map(|(a, d)| (*a, d.as_str())), &p.to);
            (owed != 0).then(|| [Cell::from(name), owed.into()].into_iter().chain(ages.map(Cell::from)).collect())
        })
        .collect();
    let columns = [
        ("Supplier", Kind::Text),
        ("Owed", Kind::Money),
        ("Up to 30 days", Kind::Money),
        ("31 to 60", Kind::Money),
        ("61 to 90", Kind::Money),
        ("Over 90", Kind::Money),
    ];
    Ok(Table::new(&columns, rows, "All clinics together, on the last day chosen. Payments settle the oldest bills first; less than zero means you paid ahead.")
        .with_totals())
}
