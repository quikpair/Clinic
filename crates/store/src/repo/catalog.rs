//! Editing the lab test and scan lists and the scan rooms (mock-up docs/mockups/lab-scan-lists.html, port step 6e;
//! today's LabCatalogController and RadiologyCatalogController). Reports already given are frozen, and a result keeps
//! the normal values it was entered with, so changing a test never changes old results.

use super::lab::{self, V, insert, update};
use super::radiology;
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::lab::{parse_milli, show_milli};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const SPECIMENS: [&str; 10] = ["blood", "serum", "plasma", "urine", "stool", "swab", "sputum", "csf", "fluid", "other"];
pub const MODALITIES: [&str; 5] = ["xray", "ultrasound", "ct", "mri", "mammography"];
/// ₹10,00,000, today's limit.
const MAX_PRICE: i64 = 100_000_000;

fn bad<T>(m: impl Into<String>) -> Result<T> {
    Err(StoreError::Invalid(m.into()))
}

/// Trimmed; None when empty.
fn some(s: &str) -> Option<&str> {
    Some(s.trim()).filter(|s| !s.is_empty())
}

fn short<'a>(s: &'a str, what: &str, max: usize) -> Result<Option<&'a str>> {
    match some(s) {
        Some(s) if s.chars().count() > max => bad(format!("{what}: at most {max} letters")),
        s => Ok(s),
    }
}

fn needed<'a>(s: &'a str, what: &str, max: usize) -> Result<&'a str> {
    short(s, what, max)?.ok_or_else(|| StoreError::Invalid(format!("Write {what}")))
}

fn code_of(s: &str, max: usize) -> Result<String> {
    let c = needed(s, "the code", max)?.to_ascii_uppercase();
    if c.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') { Ok(c) } else { bad("Code: only letters, numbers and -") }
}

fn price_of(p: Option<i64>) -> Result<i64> {
    match p {
        Some(p) if (0..=MAX_PRICE).contains(&p) => Ok(p),
        Some(_) => bad("Price: between ₹0 and ₹10,00,000"),
        None => bad("Write the price"),
    }
}

/// The billing service follows the list: name, price, and whether it can be billed.
async fn follow_service(tx: &mut Tx, service: &str, name: &str, price: i64, on: bool) -> Result<()> {
    let cols = [("name", V::T(Some(name))), ("default_price", V::N(Some(price))), ("is_active", V::N(Some(on.into())))];
    update(tx, "services", service, &cols).await
}

async fn count(tx: &mut Tx, sql: &str, id: &str) -> Result<i64> {
    let q = tx.sql(sql);
    Ok(sqlx::query_scalar(&q).bind(id).fetch_one(&mut *tx.tx).await?)
}

// ---------------------------------------------------------------- lab tests

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct RangeRow {
    #[serde(skip)]
    pub lab_test_id: String,
    pub sex: String,
    pub age_min_days: Option<i64>,
    pub age_max_days: Option<i64>,
    pub low: Option<i64>,
    pub high: Option<i64>,
    pub text: Option<String>,
}

/// A test as the list's editor sees it (also those not in use).
#[derive(Debug, Clone, Serialize)]
pub struct TestFull {
    #[serde(flatten)]
    pub test: lab::Test,
    pub choices: Vec<String>,
    pub ranges: Vec<RangeRow>,
    /// Test ids of a panel, in print order.
    pub components: Vec<String>,
    /// Has results: unit and kind of result are locked.
    pub used: bool,
}

pub async fn tests(db: &Db) -> Result<Vec<TestFull>> {
    let all = lab::all_tests(db).await?;
    let ranges: Vec<RangeRow> =
        sqlx::query_as("SELECT lab_test_id, sex, age_min_days, age_max_days, low, high, text FROM lab_test_ranges WHERE deleted_at IS NULL ORDER BY sort")
            .fetch_all(db.pool())
            .await?;
    let parts: Vec<(String, String)> =
        sqlx::query_as("SELECT panel_id, component_id FROM lab_panel_components WHERE deleted_at IS NULL ORDER BY sort").fetch_all(db.pool()).await?;
    let used: BTreeSet<String> = sqlx::query_scalar("SELECT DISTINCT lab_test_id FROM lab_results").fetch_all(db.pool()).await?.into_iter().collect();
    Ok(all
        .into_iter()
        .map(|t| TestFull {
            choices: t.option_list(),
            ranges: ranges.iter().filter(|r| r.lab_test_id == t.id).cloned().collect(),
            components: parts.iter().filter(|p| p.0 == t.id).map(|p| p.1.clone()).collect(),
            used: used.contains(&t.id),
            test: t,
        })
        .collect())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RangeInput {
    pub sex: String,
    pub age_min_days: Option<i64>,
    pub age_max_days: Option<i64>,
    pub low: String,
    pub high: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TestInput {
    /// Only for a new test.
    pub code: String,
    /// Only for a new test.
    pub panel: bool,
    pub name: String,
    /// The section's name; a new one is added.
    pub section: String,
    pub loinc: String,
    pub specimen_type: String,
    pub container: String,
    pub result_type: String,
    pub choices: Vec<String>,
    pub unit: String,
    pub decimals: i64,
    pub critical_low: String,
    pub critical_high: String,
    pub tat_hours: i64,
    /// Can be ordered on its own (needs a price).
    pub orderable: bool,
    pub price: Option<i64>,
    pub active: bool,
    pub ranges: Vec<RangeInput>,
    pub components: Vec<String>,
}

fn number(s: &str, what: &str) -> Result<Option<i64>> {
    match some(s) {
        None => Ok(None),
        Some(t) => match parse_milli(t, 3) {
            Some(v) => Ok(Some(v)),
            None => bad(format!("{what}: write a number with at most 3 decimal places")),
        },
    }
}

struct Checked {
    sex: String,
    min: Option<i64>,
    max: Option<i64>,
    low: Option<i64>,
    high: Option<i64>,
    text: Option<String>,
}

fn check_ranges(t: &TestInput, kind: &str, choices: &[String]) -> Result<Vec<Checked>> {
    if t.ranges.len() > 20 {
        return bad("Normal values: at most 20 rows");
    }
    let mut out = Vec::new();
    for r in &t.ranges {
        if !matches!(r.sex.as_str(), "any" | "male" | "female") {
            return bad("Normal values: choose who they are for");
        }
        if r.age_min_days.is_some_and(|a| a < 0)
            || r.age_max_days.is_some_and(|a| a < 0)
            || matches!((r.age_min_days, r.age_max_days), (Some(a), Some(b)) if a > b)
        {
            return bad("Normal values: the first age must be below the second");
        }
        let c = if kind == "numeric" {
            let (low, high) = (number(&r.low, "Normal values")?, number(&r.high, "Normal values")?);
            if low.is_none() && high.is_none() {
                return bad("Normal values: write the lowest or the highest value");
            }
            if matches!((low, high), (Some(a), Some(b)) if a > b) {
                return bad("Normal values: the low value is above the high one");
            }
            Checked { sex: r.sex.clone(), min: r.age_min_days, max: r.age_max_days, low, high, text: None }
        } else {
            let text = needed(&r.text, "the normal result", 80)?;
            // A normal result that is not one of the choices would mark every patient abnormal.
            let text = match (kind, choices.iter().find(|c| c.eq_ignore_ascii_case(text))) {
                ("select", None) => return bad(format!("Normal result \"{text}\" is not one of the choices")),
                (_, Some(c)) => c.clone(),
                _ => text.to_owned(),
            };
            Checked { sex: r.sex.clone(), min: r.age_min_days, max: r.age_max_days, low: None, high: None, text: Some(text) }
        };
        if out.iter().any(|o: &Checked| (&o.sex, o.min, o.max) == (&c.sex, c.min, c.max)) {
            return bad("Normal values: two rows are for the same people");
        }
        out.push(c);
    }
    Ok(out)
}

async fn section(tx: &mut Tx, name: &str) -> Result<Option<String>> {
    let Some(name) = short(name, "Section", 80)? else { return Ok(None) };
    let all: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT id, name, sort FROM lab_test_categories WHERE deleted_at IS NULL ORDER BY sort").fetch_all(&mut *tx.tx).await?;
    if let Some(c) = all.iter().find(|c| c.1.to_lowercase() == name.to_lowercase()) {
        return Ok(Some(c.0.clone()));
    }
    let id = new_id();
    let sort = all.iter().map(|c| c.2).max().unwrap_or(-1) + 1;
    insert(tx, "lab_test_categories", &id, &[("name", V::T(Some(name))), ("sort", V::N(Some(sort)))]).await?;
    Ok(Some(id))
}

/// Add a test or panel (`id` None) or change one. Returns its id.
pub async fn save_test(db: &Db, id: Option<&str>, t: &TestInput) -> Result<String> {
    lab::provision(db).await?;
    let mut tx = db.begin().await?;
    let id = save_test_in(&mut tx, id, t).await?;
    tx.commit().await?;
    Ok(id)
}

/// The test as it is now, to change a part of it.
pub(crate) async fn test_now(tx: &mut Tx, id: &str) -> Result<TestInput> {
    let t = lab::test_by_id(tx, id).await?;
    let q = tx.sql("SELECT id, lab_test_id, sex, age_min_days, age_max_days, low, high, text FROM lab_test_ranges WHERE lab_test_id = ? AND deleted_at IS NULL ORDER BY sort");
    let ranges: Vec<RangeRow> = sqlx::query_as(&q).bind(id).fetch_all(&mut *tx.tx).await?;
    let n = |v: Option<i64>| v.map(|v| show_milli(v, 3)).unwrap_or_default();
    Ok(TestInput {
        choices: t.option_list(),
        ranges: ranges
            .into_iter()
            .map(|r| RangeInput {
                sex: r.sex,
                age_min_days: r.age_min_days,
                age_max_days: r.age_max_days,
                low: n(r.low),
                high: n(r.high),
                text: r.text.unwrap_or_default(),
            })
            .collect(),
        components: vec![],
        code: t.code,
        panel: t.is_panel == 1,
        name: t.name,
        section: t.category.unwrap_or_default(),
        loinc: t.loinc.unwrap_or_default(),
        specimen_type: t.specimen_type,
        container: t.container.unwrap_or_default(),
        result_type: t.result_type,
        unit: t.unit.unwrap_or_default(),
        decimals: t.decimals,
        critical_low: n(t.critical_low),
        critical_high: n(t.critical_high),
        tat_hours: t.tat_hours,
        orderable: t.is_orderable == 1,
        price: t.price,
        active: t.is_active == 1,
    })
}

pub(crate) async fn save_test_in(tx: &mut Tx, id: Option<&str>, t: &TestInput) -> Result<String> {
    let name = needed(&t.name, "the name", 160)?;
    if !SPECIMENS.contains(&t.specimen_type.as_str()) {
        return bad("Choose the sample");
    }
    if !(1..=720).contains(&t.tat_hours) {
        return bad("Ready in: between 1 and 720 hours");
    }
    let container = short(&t.container, "Tube", 40)?;
    let loinc = short(&t.loinc, "LOINC code", 16)?;
    if loinc.is_some_and(|l| !l.split_once('-').is_some_and(|(a, b)| !a.is_empty() && b.len() == 1 && (a.to_owned() + b).chars().all(|c| c.is_ascii_digit()))) {
        return bad("LOINC code: like 718-7");
    }
    let old = match id {
        Some(id) => Some(lab::test_by_id(tx, id).await?),
        None => None,
    };
    let panel = old.as_ref().map_or(t.panel, |o| o.is_panel == 1);
    let price = if t.orderable || panel { Some(price_of(t.price)?) } else { None };
    // A panel only groups tests: it has no result of its own.
    let kind = if panel { "numeric" } else { t.result_type.as_str() };
    let unit = if panel || kind != "numeric" { None } else { short(&t.unit, "Unit", 24)? };
    let decimals = if panel {
        1
    } else if kind == "numeric" {
        t.decimals
    } else {
        0
    };
    if !matches!(kind, "numeric" | "select" | "text") {
        return bad("Choose the kind of result");
    }
    if !(0..=3).contains(&decimals) {
        return bad("Decimal places: 0 to 3");
    }
    let mut choices: Vec<String> = vec![];
    if kind == "select" {
        for c in t.choices.iter().filter_map(|c| some(c)) {
            if c.chars().count() > 60 {
                return bad("Choices: at most 60 letters each");
            }
            if !choices.iter().any(|x| x.eq_ignore_ascii_case(c)) {
                choices.push(c.to_owned());
            }
        }
        if !(2..=20).contains(&choices.len()) {
            return bad("Write 2 to 20 choices, one on each line");
        }
    }
    let (mut low, mut high) = (None, None);
    if kind == "numeric" && !panel {
        (low, high) = (number(&t.critical_low, "Tell the doctor at once")?, number(&t.critical_high, "Tell the doctor at once")?);
        if matches!((low, high), (Some(a), Some(b)) if a >= b) {
            return bad("Tell the doctor at once: Below must be less than Above");
        }
    }
    let ranges = if panel { vec![] } else { check_ranges(t, kind, &choices)? };
    if let Some(o) = old.as_ref().filter(|_| !panel)
        && count(tx, "SELECT CAST(COUNT(*) AS BIGINT) FROM lab_results WHERE lab_test_id = ?", &o.id).await? > 0
    {
        if o.result_type != kind || o.unit.as_deref() != unit {
            return Err(StoreError::Conflict(
                "This test has results already, so its unit and kind of result cannot change. Make a new test and switch this one off.".into(),
            ));
        }
        if decimals < o.decimals {
            return Err(StoreError::Conflict("This test has results already; fewer decimal places would round them.".into()));
        }
    }
    let category = section(tx, &t.section).await?;
    let code = match &old {
        Some(o) => o.code.clone(),
        None => {
            let code = code_of(&t.code, 30)?;
            if count(tx, "SELECT CAST(COUNT(*) AS BIGINT) FROM lab_tests WHERE code = ?", &code).await? > 0 {
                return Err(StoreError::Conflict(format!("The code {code} is in use already")));
            }
            code
        }
    };
    let mut service = old.as_ref().and_then(|o| o.service_id.clone());
    if let Some(p) = price {
        if service.is_none() {
            service = Some(lab::service(tx, &code, name, p).await?);
        }
        follow_service(tx, service.as_deref().unwrap_or_default(), name, p, t.active && t.orderable).await?;
    } else if let (Some(s), Some(o)) = (&service, &old) {
        follow_service(tx, s, name, o.price.unwrap_or(0), false).await?;
    }
    let options = (!choices.is_empty()).then(|| serde_json::to_string(&choices).unwrap_or_default());
    let mut cols = vec![
        ("category_id", V::T(category.as_deref())),
        ("service_id", V::T(service.as_deref())),
        ("name", V::T(Some(name))),
        ("loinc", V::T(loinc)),
        ("specimen_type", V::T(Some(&t.specimen_type))),
        ("container", V::T(container)),
        ("result_type", V::T(Some(kind))),
        ("options", V::T(options.as_deref())),
        ("unit", V::T(unit)),
        ("decimals", V::N(Some(decimals))),
        ("critical_low", V::N(low)),
        ("critical_high", V::N(high)),
        ("tat_hours", V::N(Some(t.tat_hours))),
        ("is_orderable", V::N(Some(t.orderable.into()))),
        ("is_active", V::N(Some(t.active.into()))),
    ];
    let id = match &old {
        Some(o) => {
            update(tx, "lab_tests", &o.id, &cols).await?;
            o.id.clone()
        }
        None => {
            let id = new_id();
            let last: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COALESCE(MAX(sort), 0) AS BIGINT) FROM lab_tests")).fetch_one(&mut *tx.tx).await?;
            cols.extend([("code", V::T(Some(&code))), ("is_panel", V::N(Some(panel.into()))), ("sort", V::N(Some(last + 1)))]);
            insert(tx, "lab_tests", &id, &cols).await?;
            id
        }
    };
    if panel {
        save_components(tx, &id, &t.components).await?
    } else {
        save_ranges(tx, &id, &ranges).await?
    }
    Ok(id)
}

async fn save_ranges(tx: &mut Tx, test: &str, new: &[Checked]) -> Result<()> {
    type Old = (String, String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<String>);
    let q =
        tx.sql("SELECT id, sex, age_min_days, age_max_days, low, high, text FROM lab_test_ranges WHERE lab_test_id = ? AND deleted_at IS NULL ORDER BY sort");
    let old: Vec<Old> = sqlx::query_as(&q).bind(test).fetch_all(&mut *tx.tx).await?;
    let same = old.len() == new.len() && old.iter().zip(new).all(|(o, n)| (&o.1, o.2, o.3, o.4, o.5, &o.6) == (&n.sex, n.min, n.max, n.low, n.high, &n.text));
    if same {
        return Ok(());
    }
    for o in &old {
        update(tx, "lab_test_ranges", &o.0, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    }
    for (i, r) in new.iter().enumerate() {
        insert(
            tx,
            "lab_test_ranges",
            &new_id(),
            &[
                ("lab_test_id", V::T(Some(test))),
                ("sex", V::T(Some(&r.sex))),
                ("age_min_days", V::N(r.min)),
                ("age_max_days", V::N(r.max)),
                ("low", V::N(r.low)),
                ("high", V::N(r.high)),
                ("text", V::T(r.text.as_deref())),
                ("sort", V::N(Some(i as i64))),
            ],
        )
        .await?;
    }
    Ok(())
}

async fn save_components(tx: &mut Tx, panel: &str, new: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    if new.is_empty() || new.len() > 40 {
        return bad("A panel has 1 to 40 tests");
    }
    for c in new {
        let t = lab::test_by_id(tx, c).await?;
        if t.is_panel == 1 {
            return bad("A panel cannot hold another panel");
        }
        if !seen.insert(c) {
            return bad(format!("{} is in the panel twice", t.name));
        }
    }
    let q = tx.sql("SELECT id, component_id FROM lab_panel_components WHERE panel_id = ? AND deleted_at IS NULL ORDER BY sort");
    let old: Vec<(String, String)> = sqlx::query_as(&q).bind(panel).fetch_all(&mut *tx.tx).await?;
    if old.iter().map(|o| &o.1).eq(new.iter()) {
        return Ok(());
    }
    for o in &old {
        update(tx, "lab_panel_components", &o.0, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    }
    for (i, c) in new.iter().enumerate() {
        let cols = [("panel_id", V::T(Some(panel))), ("component_id", V::T(Some(c.as_str()))), ("sort", V::N(Some(i as i64)))];
        insert(tx, "lab_panel_components", &new_id(), &cols).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------- scans

#[derive(Debug, Clone, Serialize)]
pub struct ScanFull {
    #[serde(flatten)]
    pub scan: radiology::Scan,
    pub template: Option<String>,
}

pub async fn scans(db: &Db) -> Result<Vec<ScanFull>> {
    Ok(radiology::all_scans(db).await?.into_iter().map(|s| ScanFull { template: s.report_template.clone(), scan: s }).collect())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ScanInput {
    /// Only for a new scan.
    pub code: String,
    pub name: String,
    pub modality: String,
    pub body_site: String,
    pub duration_minutes: i64,
    pub contrast: bool,
    pub preparation: String,
    pub template: String,
    pub price: Option<i64>,
    pub active: bool,
}

pub async fn save_scan(db: &Db, id: Option<&str>, s: &ScanInput) -> Result<String> {
    radiology::provision(db).await?;
    let mut tx = db.begin().await?;
    let id = save_scan_in(&mut tx, id, s).await?;
    tx.commit().await?;
    Ok(id)
}

/// The scan as it is now, to change a part of it.
pub(crate) async fn scan_now(tx: &mut Tx, id: &str) -> Result<ScanInput> {
    let s = radiology::scan_by_id(tx, id).await?;
    Ok(ScanInput {
        code: s.code,
        name: s.name,
        modality: s.modality,
        body_site: s.body_site.unwrap_or_default(),
        duration_minutes: s.duration_minutes,
        contrast: s.contrast == 1,
        preparation: s.preparation.unwrap_or_default(),
        template: s.report_template.unwrap_or_default(),
        price: s.price,
        active: s.is_active == 1,
    })
}

pub(crate) async fn save_scan_in(tx: &mut Tx, id: Option<&str>, s: &ScanInput) -> Result<String> {
    let name = needed(&s.name, "the name", 160)?;
    if !MODALITIES.contains(&s.modality.as_str()) {
        return bad("Choose the kind of scan");
    }
    if !(5..=240).contains(&s.duration_minutes) {
        return bad("Minutes: between 5 and 240");
    }
    let price = price_of(s.price)?;
    let (site, prep, template) =
        (short(&s.body_site, "Body part", 60)?, short(&s.preparation, "Preparation", 500)?, short(&s.template, "The report's starting text", 10_000)?);
    let old = match id {
        Some(id) => Some(radiology::scan_by_id(tx, id).await?),
        None => None,
    };
    let code = match &old {
        Some(o) => o.code.clone(),
        None => {
            let code = code_of(&s.code, 20)?;
            if count(tx, "SELECT CAST(COUNT(*) AS BIGINT) FROM radiology_services WHERE code = ?", &code).await? > 0 {
                return Err(StoreError::Conflict(format!("The code {code} is in use already")));
            }
            code
        }
    };
    let service = match old.as_ref().and_then(|o| o.service_id.clone()) {
        Some(s) => s,
        None => radiology::service(tx, &code, name, price).await?,
    };
    follow_service(tx, &service, name, price, s.active).await?;
    let mut cols = vec![
        ("service_id", V::T(Some(service.as_str()))),
        ("name", V::T(Some(name))),
        ("modality", V::T(Some(&s.modality))),
        ("body_site", V::T(site)),
        ("duration_minutes", V::N(Some(s.duration_minutes))),
        ("contrast", V::N(Some(s.contrast.into()))),
        ("preparation", V::T(prep)),
        ("report_template", V::T(template)),
        ("is_active", V::N(Some(s.active.into()))),
    ];
    let id = match &old {
        Some(o) => {
            update(tx, "radiology_services", &o.id, &cols).await?;
            o.id.clone()
        }
        None => {
            let id = new_id();
            let last: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COALESCE(MAX(sort), 0) AS BIGINT) FROM radiology_services")).fetch_one(&mut *tx.tx).await?;
            cols.extend([("code", V::T(Some(code.as_str()))), ("sort", V::N(Some(last + 1)))]);
            insert(tx, "radiology_services", &id, &cols).await?;
            id
        }
    };
    Ok(id)
}

// ---------------------------------------------------------------- scan rooms

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RoomInput {
    /// Only for a new room.
    pub clinic_id: String,
    pub name: String,
    pub modalities: Vec<String>,
}

/// Clinics (id, name) a room can be in.
pub async fn clinics(db: &Db) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as("SELECT id, name FROM clinics WHERE deleted_at IS NULL ORDER BY name").fetch_all(db.pool()).await?)
}

/// The clinic of a room (to check who may change it).
pub async fn room_clinic(db: &Db, id: &str) -> Result<String> {
    let q = db.sql("SELECT clinic_id FROM scan_rooms WHERE id = ? AND deleted_at IS NULL");
    sqlx::query_scalar(&q).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

pub async fn save_room(db: &Db, id: Option<&str>, r: &RoomInput) -> Result<String> {
    let name = needed(&r.name, "the room's name", 60)?;
    let kinds: Vec<&str> = MODALITIES.into_iter().filter(|m| r.modalities.iter().any(|x| x == m)).collect();
    if kinds.is_empty() {
        return bad("Tick the scans done in this room");
    }
    let kinds = kinds.join(",");
    let mut tx = db.begin().await?;
    let cols = [("name", V::T(Some(name))), ("modalities", V::T(Some(&kinds)))];
    let id = match id {
        Some(id) => {
            update(&mut tx, "scan_rooms", id, &cols).await?;
            id.to_owned()
        }
        None => {
            if count(&mut tx, "SELECT CAST(COUNT(*) AS BIGINT) FROM clinics WHERE id = ? AND deleted_at IS NULL", &r.clinic_id).await? == 0 {
                return bad("Choose the clinic");
            }
            let sort = count(&mut tx, "SELECT CAST(COALESCE(MAX(sort), 0) AS BIGINT) FROM scan_rooms WHERE clinic_id = ?", &r.clinic_id).await? + 1;
            let id = new_id();
            let [a, b] = cols;
            insert(&mut tx, "scan_rooms", &id, &[("clinic_id", V::T(Some(&r.clinic_id))), a, b, ("sort", V::N(Some(sort)))]).await?;
            id
        }
    };
    tx.commit().await?;
    Ok(id)
}

pub async fn remove_room(db: &Db, id: &str) -> Result<()> {
    let clinic = room_clinic(db, id).await?;
    let mut tx = db.begin().await?;
    let busy =
        count(&mut tx, "SELECT CAST(COUNT(*) AS BIGINT) FROM scan_exams WHERE room_id = ? AND status IN ('booked', 'in_progress') AND deleted_at IS NULL", id)
            .await?;
    if busy > 0 {
        return Err(StoreError::Conflict(format!(
            "{busy} scan{} booked in this room. Move {} first.",
            if busy == 1 { " is" } else { "s are" },
            if busy == 1 { "it" } else { "them" }
        )));
    }
    if count(&mut tx, "SELECT CAST(COUNT(*) AS BIGINT) FROM scan_rooms WHERE clinic_id = ? AND deleted_at IS NULL", &clinic).await? <= 1 {
        return Err(StoreError::Conflict("This is the clinic's only scan room. Rename it, or add another first.".into()));
    }
    update(&mut tx, "scan_rooms", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await
}
