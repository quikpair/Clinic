//! Laboratory (port step 6a; mock-up docs/mockups/laboratory.html; today's docs/laboratory.md):
//! order → sample → results → verify → report. Doctor orders come from Complete in the consultation (billed with the
//! visit); the lab desk registers walk-ins and outside referrals (billed at the lab). Numbers are thousandths.

use super::billing::{self, CounterBill, ExtraLine, InvoiceOut, PaymentIn};
use super::encounters::{self, ChargeIn};
use super::notifications::{self, New, To};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::lab::{self as rules, Range};
use clinicflow_domain::numbering;
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- small write helpers

#[derive(Clone, Copy)]
pub(crate) enum V<'a> {
    T(Option<&'a str>),
    N(Option<i64>),
}

fn v_json(cols: &[(&str, V)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in cols {
        m.insert(
            (*k).into(),
            match v {
                V::T(t) => json!(t),
                V::N(n) => json!(n),
            },
        );
    }
    Value::Object(m)
}

pub(crate) async fn insert(tx: &mut Tx, table: &str, id: &str, cols: &[(&str, V<'_>)]) -> Result<()> {
    let names: Vec<&str> = cols.iter().map(|(k, _)| *k).collect();
    let marks = vec!["?"; cols.len() + 4].join(", ");
    let q = tx.sql(&format!("INSERT INTO {table} (id, {}, version, updated_at, updated_by_device) VALUES ({marks})", names.join(", ")));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q).bind(id);
    for (_, v) in cols {
        query = match v {
            V::T(t) => query.bind(*t),
            V::N(n) => query.bind(*n),
        };
    }
    query.bind(1_i64).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    tx.log(table, id, "insert", &v_json(cols)).await
}

pub(crate) async fn update(tx: &mut Tx, table: &str, id: &str, cols: &[(&str, V<'_>)]) -> Result<()> {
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
    tx.log(table, id, "update", &v_json(cols)).await
}

fn new_id() -> String {
    clinicflow_domain::new_id()
}

/// Midnight (India time) of today, in ms.
pub(crate) fn day_start_ms() -> i64 {
    let now = now_ms();
    now - ((now / 1000 + 19_800).rem_euclid(86_400)) * 1000 - now % 1000
}

// ---------------------------------------------------------------- catalog

/// A test in the catalog, with its price from the billing service.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Test {
    pub id: String,
    pub category: Option<String>,
    pub service_id: Option<String>,
    pub code: String,
    pub name: String,
    pub loinc: Option<String>,
    pub specimen_type: String,
    pub container: Option<String>,
    pub result_type: String,
    #[serde(skip)]
    pub options: Option<String>,
    pub unit: Option<String>,
    pub decimals: i64,
    pub critical_low: Option<i64>,
    pub critical_high: Option<i64>,
    pub tat_hours: i64,
    pub is_panel: i64,
    pub is_orderable: i64,
    pub is_active: i64,
    pub price: Option<i64>,
}

impl Test {
    pub fn option_list(&self) -> Vec<String> {
        self.options.as_deref().and_then(|o| serde_json::from_str(o).ok()).unwrap_or_default()
    }
}

const TEST_COLS: &str = "t.id, c.name AS category, t.service_id, t.code, t.name, t.loinc, t.specimen_type, t.container, t.result_type, t.options, t.unit, \
    t.decimals, t.critical_low, t.critical_high, t.tat_hours, t.is_panel, t.is_orderable, t.is_active, s.default_price AS price \
    FROM lab_tests t LEFT JOIN lab_test_categories c ON c.id = t.category_id LEFT JOIN services s ON s.id = t.service_id";

/// What doctors and the lab desk can order, by section; with price.
pub async fn catalog(db: &Db) -> Result<Vec<Test>> {
    provision(db).await?;
    Ok(sqlx::query_as(&format!("SELECT {TEST_COLS} WHERE t.is_orderable = 1 AND t.is_active = 1 AND t.deleted_at IS NULL ORDER BY c.sort, t.sort, t.name"))
        .fetch_all(db.pool())
        .await?)
}

/// Every test and panel, also those not in use, for the list's editor.
pub(crate) async fn all_tests(db: &Db) -> Result<Vec<Test>> {
    provision(db).await?;
    Ok(sqlx::query_as(&format!("SELECT {TEST_COLS} WHERE t.deleted_at IS NULL ORDER BY c.sort, t.sort, t.name")).fetch_all(db.pool()).await?)
}

pub(crate) async fn test_by_id(tx: &mut Tx, id: &str) -> Result<Test> {
    sqlx::query_as(&tx.sql(&format!("SELECT {TEST_COLS} WHERE t.id = ? AND t.deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or_else(|| StoreError::Invalid("Unknown lab test".into()))
}

/// A panel's tests in print order, or the test itself.
async fn parts(tx: &mut Tx, test: &Test) -> Result<Vec<Test>> {
    if test.is_panel == 0 {
        return Ok(vec![test.clone()]);
    }
    Ok(sqlx::query_as(&tx.sql(&format!(
        "SELECT {TEST_COLS} JOIN lab_panel_components pc ON pc.component_id = t.id AND pc.deleted_at IS NULL WHERE pc.panel_id = ? ORDER BY pc.sort"
    )))
    .bind(&test.id)
    .fetch_all(&mut *tx.tx)
    .await?)
}

async fn ranges(tx: &mut Tx, test_id: &str) -> Result<Vec<Range>> {
    let rows: Vec<RangeRow> = sqlx::query_as(
        &tx.sql("SELECT sex, age_min_days, age_max_days, low, high, text FROM lab_test_ranges WHERE lab_test_id = ? AND deleted_at IS NULL ORDER BY sort"),
    )
    .bind(test_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    Ok(rows.into_iter().map(|(sex, age_min_days, age_max_days, low, high, text)| Range { sex, age_min_days, age_max_days, low, high, text }).collect())
}

type Seed = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    i64,
    i64,
    Option<(i64, i64)>,
    i64,
    Vec<SeedRange>,
    Option<&'static [&'static str]>,
);
type SeedRange = (&'static str, Option<i64>, Option<i64>, Option<i64>, Option<&'static str>);

const ADULT: i64 = 18 * 365;

/// Today's starter catalog (`LabDefaults`): 5 sections, 28 tests, 5 panels. Common adult ranges that each lab must
/// confirm against its own analysers. Code, name, section, LOINC, unit, container, decimals, price (₹, 0 = not
/// orderable on its own), critical limits, turnaround hours, ranges (sex, from-age days, low, high, text), options.
fn seeds() -> Vec<Seed> {
    let m = |l: i64, h: i64| -> SeedRange { ("male", Some(ADULT), Some(l), Some(h), None) };
    let f = |l: i64, h: i64| -> SeedRange { ("female", Some(ADULT), Some(l), Some(h), None) };
    let a = |l: Option<i64>, h: Option<i64>| -> SeedRange { ("any", None, l, h, None) };
    let t = |s: &'static str| -> SeedRange { ("any", None, None, None, Some(s)) };
    let (edta, plain, fl, urine) = ("EDTA (lavender)", "Plain / SST (red)", "Fluoride (grey)", "Urine container");
    const NEG: &[&str] = &["Negative", "Positive"];
    const MP: &[&str] = &["Negative", "Positive for P. falciparum", "Positive for P. vivax", "Positive (mixed)"];
    const PLUS: &[&str] = &["Nil", "Trace", "+", "++", "+++", "++++"];
    // Values below are thousandths.
    let k = |v: f64| (v * 1000.0).round() as i64;
    vec![
        (
            "HB",
            "Haemoglobin",
            "Haematology",
            "718-7",
            Some("g/dL"),
            edta,
            1,
            100,
            Some((k(7.0), k(20.0))),
            4,
            vec![m(k(13.0), k(17.0)), f(k(12.0), k(15.0)), a(Some(k(11.5)), Some(k(15.5)))],
            None,
        ),
        (
            "TLC",
            "Total leucocyte count",
            "Haematology",
            "6690-2",
            Some("10³/µL"),
            edta,
            1,
            100,
            Some((k(2.0), k(30.0))),
            4,
            vec![a(Some(k(4.0)), Some(k(11.0)))],
            None,
        ),
        ("RBC", "RBC count", "Haematology", "789-8", Some("10⁶/µL"), edta, 2, 0, None, 4, vec![m(k(4.5), k(5.5)), f(k(3.8), k(4.8))], None),
        ("HCT", "Haematocrit (PCV)", "Haematology", "4544-3", Some("%"), edta, 1, 0, None, 4, vec![m(k(40.0), k(50.0)), f(k(36.0), k(46.0))], None),
        (
            "PLT",
            "Platelet count",
            "Haematology",
            "777-3",
            Some("10³/µL"),
            edta,
            0,
            120,
            Some((k(50.0), k(1000.0))),
            4,
            vec![a(Some(k(150.0)), Some(k(410.0)))],
            None,
        ),
        ("ESR", "ESR", "Haematology", "4537-7", Some("mm/hr"), edta, 0, 80, None, 4, vec![m(0, k(15.0)), f(0, k(20.0))], None),
        (
            "FBS",
            "Fasting blood glucose",
            "Biochemistry",
            "1558-6",
            Some("mg/dL"),
            fl,
            0,
            80,
            Some((k(40.0), k(400.0))),
            4,
            vec![a(Some(k(70.0)), Some(k(100.0)))],
            None,
        ),
        (
            "PPBS",
            "Post-prandial blood glucose",
            "Biochemistry",
            "1521-4",
            Some("mg/dL"),
            fl,
            0,
            80,
            Some((k(40.0), k(400.0))),
            4,
            vec![a(Some(k(70.0)), Some(k(140.0)))],
            None,
        ),
        (
            "RBS",
            "Random blood glucose",
            "Biochemistry",
            "2345-7",
            Some("mg/dL"),
            fl,
            0,
            80,
            Some((k(40.0), k(400.0))),
            2,
            vec![a(Some(k(70.0)), Some(k(140.0)))],
            None,
        ),
        ("HBA1C", "HbA1c", "Biochemistry", "4548-4", Some("%"), edta, 1, 450, None, 24, vec![a(Some(k(4.0)), Some(k(5.6)))], None),
        ("CREAT", "Serum creatinine", "Biochemistry", "2160-0", Some("mg/dL"), plain, 2, 150, None, 24, vec![m(k(0.7), k(1.3)), f(k(0.6), k(1.1))], None),
        ("UREA", "Blood urea", "Biochemistry", "3091-6", Some("mg/dL"), plain, 0, 150, None, 24, vec![a(Some(k(15.0)), Some(k(40.0)))], None),
        (
            "NA",
            "Sodium",
            "Biochemistry",
            "2951-2",
            Some("mmol/L"),
            plain,
            0,
            150,
            Some((k(120.0), k(160.0))),
            24,
            vec![a(Some(k(136.0)), Some(k(145.0)))],
            None,
        ),
        ("K", "Potassium", "Biochemistry", "2823-3", Some("mmol/L"), plain, 1, 150, Some((k(2.5), k(6.5))), 24, vec![a(Some(k(3.5)), Some(k(5.1)))], None),
        ("TC", "Total cholesterol", "Biochemistry", "2093-3", Some("mg/dL"), plain, 0, 150, None, 24, vec![a(None, Some(k(200.0)))], None),
        ("TG", "Triglycerides", "Biochemistry", "2571-8", Some("mg/dL"), plain, 0, 0, None, 24, vec![a(None, Some(k(150.0)))], None),
        ("HDL", "HDL cholesterol", "Biochemistry", "2085-9", Some("mg/dL"), plain, 0, 0, None, 24, vec![m(k(40.0), k(999.0)), f(k(50.0), k(999.0))], None),
        ("LDL", "LDL cholesterol", "Biochemistry", "13457-7", Some("mg/dL"), plain, 0, 0, None, 24, vec![a(None, Some(k(100.0)))], None),
        ("TBIL", "Total bilirubin", "Biochemistry", "1975-2", Some("mg/dL"), plain, 1, 0, None, 24, vec![a(Some(k(0.3)), Some(k(1.2)))], None),
        ("AST", "SGOT (AST)", "Biochemistry", "1920-8", Some("U/L"), plain, 0, 0, None, 24, vec![a(Some(0), Some(k(40.0)))], None),
        ("ALT", "SGPT (ALT)", "Biochemistry", "1742-6", Some("U/L"), plain, 0, 0, None, 24, vec![a(Some(0), Some(k(40.0)))], None),
        ("CRP", "C-reactive protein", "Serology", "1988-5", Some("mg/L"), plain, 1, 400, None, 24, vec![a(None, Some(k(6.0)))], None),
        ("NS1", "Dengue NS1 antigen", "Serology", "75377-2", None, plain, 0, 600, None, 6, vec![t("Negative")], Some(NEG)),
        ("MP", "Malaria antigen (Pf / Pv)", "Serology", "70569-9", None, edta, 0, 300, None, 4, vec![t("Negative")], Some(MP)),
        ("TSH", "TSH", "Hormones", "3016-3", Some("µIU/mL"), plain, 2, 350, None, 24, vec![a(Some(k(0.4)), Some(k(4.0)))], None),
        ("USUG", "Urine sugar", "Clinical pathology", "2350-7", None, urine, 0, 0, None, 24, vec![t("Nil")], Some(PLUS)),
        ("UALB", "Urine albumin", "Clinical pathology", "1754-1", None, urine, 0, 0, None, 24, vec![t("Nil")], Some(PLUS)),
        ("UPUS", "Urine pus cells", "Clinical pathology", "5821-4", Some("/hpf"), urine, 0, 0, None, 24, vec![a(Some(0), Some(k(5.0)))], None),
    ]
}

/// Code, name, category, specimen, price (rupees), component codes.
type PanelSeed = (&'static str, &'static str, &'static str, &'static str, i64, &'static [&'static str]);
type RangeRow = (String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<String>);

const PANELS: [PanelSeed; 5] = [
    ("CBC", "Complete blood count", "Haematology", "EDTA (lavender)", 300, &["HB", "TLC", "RBC", "HCT", "PLT"]),
    ("LIPID", "Lipid profile", "Biochemistry", "Plain / SST (red)", 500, &["TC", "TG", "HDL", "LDL"]),
    ("LFT", "Liver function test", "Biochemistry", "Plain / SST (red)", 450, &["TBIL", "AST", "ALT"]),
    ("RFT", "Renal function test", "Biochemistry", "Plain / SST (red)", 500, &["UREA", "CREAT", "NA", "K"]),
    ("URINE", "Urine routine", "Clinical pathology", "Urine container", 150, &["USUG", "UALB", "UPUS"]),
];

fn specimen_of(container: &str) -> &'static str {
    match container {
        "Urine container" => "urine",
        "Fluoride (grey)" => "plasma",
        "Plain / SST (red)" => "serum",
        _ => "blood",
    }
}

/// Adds the starter catalog once (a lab with no tests yet). Safe to call often.
pub async fn provision(db: &Db) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM lab_tests").fetch_one(db.pool()).await?;
    if n > 0 {
        return Ok(());
    }
    let mut tx = db.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM lab_tests").fetch_one(&mut *tx.tx).await?;
    if n > 0 {
        return Ok(());
    }
    let mut cats = BTreeMap::new();
    for (sort, name) in ["Haematology", "Biochemistry", "Serology", "Hormones", "Clinical pathology"].into_iter().enumerate() {
        let id = new_id();
        insert(&mut tx, "lab_test_categories", &id, &[("name", V::T(Some(name))), ("sort", V::N(Some(sort as i64)))]).await?;
        cats.insert(name, id);
    }
    let mut ids = BTreeMap::new();
    for (sort, (code, name, cat, loinc, unit, container, decimals, price, critical, tat, rs, options)) in seeds().into_iter().enumerate() {
        let service = if price > 0 { Some(service(&mut tx, code, name, price * 100).await?) } else { None };
        let id = new_id();
        let opts = options.map(|o| serde_json::to_string(o).unwrap_or_default());
        insert(
            &mut tx,
            "lab_tests",
            &id,
            &[
                ("category_id", V::T(cats.get(cat).map(String::as_str))),
                ("service_id", V::T(service.as_deref())),
                ("code", V::T(Some(code))),
                ("name", V::T(Some(name))),
                ("loinc", V::T(Some(loinc))),
                ("specimen_type", V::T(Some(specimen_of(container)))),
                ("container", V::T(Some(container))),
                ("result_type", V::T(Some(if options.is_some() { "select" } else { "numeric" }))),
                ("options", V::T(opts.as_deref())),
                ("unit", V::T(unit)),
                ("decimals", V::N(Some(decimals))),
                ("critical_low", V::N(critical.map(|c| c.0))),
                ("critical_high", V::N(critical.map(|c| c.1))),
                ("tat_hours", V::N(Some(tat))),
                ("is_panel", V::N(Some(0))),
                ("is_orderable", V::N(Some((price > 0) as i64))),
                ("is_active", V::N(Some(1))),
                ("sort", V::N(Some(sort as i64))),
            ],
        )
        .await?;
        for (i, (sex, from, low, high, text)) in rs.into_iter().enumerate() {
            insert(
                &mut tx,
                "lab_test_ranges",
                &new_id(),
                &[
                    ("lab_test_id", V::T(Some(&id))),
                    ("sex", V::T(Some(sex))),
                    ("age_min_days", V::N(from)),
                    ("age_max_days", V::N(None)),
                    ("low", V::N(low)),
                    ("high", V::N(high)),
                    ("text", V::T(text)),
                    ("sort", V::N(Some(i as i64))),
                ],
            )
            .await?;
        }
        ids.insert(code, id);
    }
    for (sort, (code, name, cat, container, price, components)) in PANELS.into_iter().enumerate() {
        let service = service(&mut tx, code, name, price * 100).await?;
        let id = new_id();
        insert(
            &mut tx,
            "lab_tests",
            &id,
            &[
                ("category_id", V::T(cats.get(cat).map(String::as_str))),
                ("service_id", V::T(Some(&service))),
                ("code", V::T(Some(code))),
                ("name", V::T(Some(name))),
                ("loinc", V::T(None)),
                ("specimen_type", V::T(Some(specimen_of(container)))),
                ("container", V::T(Some(container))),
                ("result_type", V::T(Some("numeric"))),
                ("options", V::T(None)),
                ("unit", V::T(None)),
                ("decimals", V::N(Some(1))),
                ("critical_low", V::N(None)),
                ("critical_high", V::N(None)),
                ("tat_hours", V::N(Some(24))),
                ("is_panel", V::N(Some(1))),
                ("is_orderable", V::N(Some(1))),
                ("is_active", V::N(Some(1))),
                ("sort", V::N(Some(100 + sort as i64))),
            ],
        )
        .await?;
        for (i, c) in components.iter().enumerate() {
            insert(
                &mut tx,
                "lab_panel_components",
                &new_id(),
                &[("panel_id", V::T(Some(&id))), ("component_id", V::T(ids.get(c).map(String::as_str))), ("sort", V::N(Some(i as i64)))],
            )
            .await?;
        }
    }
    tx.commit().await
}

/// The billing service `LAB-<code>` holding the price (paise); reused when it exists.
pub(crate) async fn service(tx: &mut Tx, code: &str, name: &str, price: i64) -> Result<String> {
    let code = format!("LAB-{code}");
    if let Some(id) = sqlx::query_scalar::<_, String>(&tx.sql("SELECT id FROM services WHERE code = ?")).bind(&code).fetch_optional(&mut *tx.tx).await? {
        return Ok(id);
    }
    let id = new_id();
    insert(
        tx,
        "services",
        &id,
        &[
            ("code", V::T(Some(&code))),
            ("name", V::T(Some(name))),
            ("category", V::T(Some("Lab"))),
            ("module", V::T(Some("laboratory"))),
            ("default_price", V::N(Some(price))),
            ("tax_rate", V::N(Some(0))),
            ("is_practitioner_fee", V::N(Some(0))),
            ("is_active", V::N(Some(1))),
        ],
    )
    .await?;
    Ok(id)
}

// ---------------------------------------------------------------- referring doctors

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReferringDoctor {
    pub id: String,
    pub name: String,
    pub qualification: Option<String>,
    pub hospital: Option<String>,
    pub phone: Option<String>,
    pub commission_type: String,
    pub commission_value: i64,
}

/// The list to look after, with those not in use.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct KeptReferrer {
    pub id: String,
    pub name: String,
    pub qualification: Option<String>,
    pub hospital: Option<String>,
    pub phone: Option<String>,
    pub is_active: i64,
}

pub async fn referrers(db: &Db) -> Result<Vec<KeptReferrer>> {
    let q = "SELECT id, name, qualification, hospital, phone, is_active FROM referring_doctors WHERE deleted_at IS NULL ORDER BY is_active DESC, name";
    Ok(sqlx::query_as(q).fetch_all(db.pool()).await?)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReferrerInput {
    pub name: String,
    pub qualification: Option<String>,
    pub hospital: Option<String>,
    pub phone: Option<String>,
    pub is_active: bool,
}

/// Add an outside doctor (`id` = None) or change one. Old orders keep the name they were printed with.
pub async fn save_referrer(db: &Db, id: Option<&str>, r: &ReferrerInput) -> Result<String> {
    let short = |v: &Option<String>, what: &str| match v.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned) {
        Some(t) if t.chars().count() > 120 => Err(StoreError::Invalid(format!("{what} is too long"))),
        t => Ok(t),
    };
    let name = short(&Some(r.name.clone()), "The name")?.ok_or_else(|| StoreError::Invalid("Write the doctor's name".into()))?;
    let (qualification, hospital, phone) = (short(&r.qualification, "Qualification")?, short(&r.hospital, "Hospital")?, short(&r.phone, "Phone")?);
    let same = referrers(db).await?;
    if id.is_some_and(|id| !same.iter().any(|d| d.id == id)) {
        return Err(StoreError::NotFound);
    }
    if same.iter().any(|d| Some(d.id.as_str()) != id && d.name.to_lowercase() == name.to_lowercase() && d.hospital == hospital) {
        return Err(StoreError::Conflict("This doctor is already in the list".into()));
    }
    let mut cols = vec![
        ("name", V::T(Some(&name))),
        ("qualification", V::T(qualification.as_deref())),
        ("hospital", V::T(hospital.as_deref())),
        ("phone", V::T(phone.as_deref())),
        ("is_active", V::N(Some(i64::from(r.is_active)))),
    ];
    let mut tx = db.begin().await?;
    let id = match id {
        Some(id) => {
            update(&mut tx, "referring_doctors", id, &cols).await?;
            id.to_owned()
        }
        None => {
            let id = new_id();
            cols.extend([("commission_type", V::T(Some("percent"))), ("commission_value", V::N(Some(0))), ("created_at", V::N(Some(now_ms())))]);
            insert(&mut tx, "referring_doctors", &id, &cols).await?;
            id
        }
    };
    tx.commit().await?;
    Ok(id)
}

pub async fn referring_doctors(db: &Db) -> Result<Vec<ReferringDoctor>> {
    Ok(sqlx::query_as(
        "SELECT id, name, qualification, hospital, phone, commission_type, commission_value FROM referring_doctors WHERE is_active = 1 AND deleted_at IS NULL ORDER BY name",
    )
    .fetch_all(db.pool())
    .await?)
}

// ---------------------------------------------------------------- orders

#[derive(Debug, Clone, Deserialize, Default)]
pub struct NewOrder {
    pub patient_id: String,
    /// Catalog test or panel ids.
    pub tests: Vec<String>,
    pub referring_doctor_id: Option<String>,
    /// A doctor not in the list yet (added to it).
    pub referring_doctor_name: Option<String>,
    #[serde(default)]
    pub urgent: bool,
    pub clinical_notes: Option<String>,
    /// Pay now; `None` leaves the bill due.
    pub payment: Option<PaymentIn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Registered {
    pub order_id: String,
    pub order_no: String,
    pub bill: InvoiceOut,
}

#[allow(clippy::too_many_arguments)]
async fn new_order(
    tx: &mut Tx,
    clinic_id: &str,
    patient_id: &str,
    encounter_id: Option<&str>,
    source: &str,
    practitioner: Option<&str>,
    referring: (Option<&str>, Option<&str>),
    urgent: bool,
    notes: Option<&str>,
    tests: &[Test],
    user_id: Option<&str>,
) -> Result<(String, String)> {
    let id = new_id();
    let order_no = tx.issue_number(numbering::LAB_ORDER, clinic_id).await?;
    let now = now_ms();
    insert(
        tx,
        "lab_orders",
        &id,
        &[
            ("clinic_id", V::T(Some(clinic_id))),
            ("patient_id", V::T(Some(patient_id))),
            ("encounter_id", V::T(encounter_id)),
            ("order_no", V::T(Some(&order_no))),
            ("source", V::T(Some(source))),
            ("requester_practitioner_id", V::T(practitioner)),
            ("referring_doctor_id", V::T(referring.0)),
            ("referring_doctor_name", V::T(referring.1)),
            ("priority", V::T(Some(if urgent { "urgent" } else { "routine" }))),
            ("status", V::T(Some("registered"))),
            ("clinical_notes", V::T(notes)),
            ("invoice_id", V::T(None)),
            ("cancel_reason", V::T(None)),
            ("registered_by", V::T(user_id)),
            ("registered_at", V::N(Some(now))),
            ("created_at", V::N(Some(now))),
        ],
    )
    .await?;
    for (i, t) in tests.iter().enumerate() {
        insert(
            tx,
            "lab_order_items",
            &new_id(),
            &[
                ("lab_order_id", V::T(Some(&id))),
                ("lab_test_id", V::T(Some(&t.id))),
                ("specimen_id", V::T(None)),
                ("display", V::T(Some(&t.name))),
                ("status", V::T(Some("pending"))),
                ("price", V::N(Some(t.price.unwrap_or(0)))),
                ("sort", V::N(Some(i as i64))),
            ],
        )
        .await?;
    }
    Ok((id, order_no))
}

async fn orderable(tx: &mut Tx, ids: &[String]) -> Result<Vec<Test>> {
    if ids.is_empty() {
        return Err(StoreError::Invalid("Pick at least one test".into()));
    }
    let mut out: Vec<Test> = Vec::new();
    for id in ids {
        let t = test_by_id(tx, id).await?;
        if t.is_orderable == 0 {
            return Err(StoreError::Invalid(format!("{} cannot be ordered on its own", t.name)));
        }
        if t.is_active == 0 {
            return Err(StoreError::Invalid(format!("{} is not in use any more; choose another test", t.name)));
        }
        if out.iter().any(|o| o.id == t.id) {
            continue;
        }
        out.push(t);
    }
    Ok(out)
}

/// The outside doctor picked from the list, or typed (added to the list): id and name.
pub(crate) async fn referrer(tx: &mut Tx, id: Option<String>, typed: Option<String>) -> Result<(Option<String>, Option<String>)> {
    let mut referring_id = id;
    if referring_id.is_none()
        && let Some(name) = &typed
    {
        let id = new_id();
        insert(
            tx,
            "referring_doctors",
            &id,
            &[
                ("name", V::T(Some(name))),
                ("qualification", V::T(None)),
                ("hospital", V::T(None)),
                ("phone", V::T(None)),
                ("commission_type", V::T(Some("percent"))),
                ("commission_value", V::N(Some(0))),
                ("is_active", V::N(Some(1))),
                ("created_at", V::N(Some(now_ms()))),
            ],
        )
        .await?;
        referring_id = Some(id);
    }
    let name = match &referring_id {
        Some(id) => sqlx::query_scalar::<_, String>(&tx.sql("SELECT name FROM referring_doctors WHERE id = ?")).bind(id).fetch_optional(&mut *tx.tx).await?,
        None => None,
    };
    Ok((referring_id, name))
}

/// Walk-in or outside referral at the lab desk: the order and its bill (paid now or left due).
pub async fn register(tx: &mut Tx, n: &NewOrder, user_id: &str, clinic_id: &str, is_admin: bool, max_discount_pct: i64) -> Result<Registered> {
    let tests = orderable(tx, &n.tests).await?;
    let trimmed = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (referring_id, name) = referrer(tx, n.referring_doctor_id.clone(), trimmed(&n.referring_doctor_name)).await?;
    let notes = trimmed(&n.clinical_notes);
    let (order_id, order_no) = new_order(
        tx,
        clinic_id,
        &n.patient_id,
        None,
        "walk_in",
        None,
        (referring_id.as_deref(), name.as_deref()),
        n.urgent,
        notes.as_deref(),
        &tests,
        Some(user_id),
    )
    .await?;
    let extra: Vec<ExtraLine> =
        tests.iter().filter_map(|t| t.service_id.clone()).map(|service_id| ExtraLine { service_id, quantity: 1, practitioner_id: None }).collect();
    let bill = CounterBill {
        patient_id: n.patient_id.clone(),
        encounter_id: None,
        invoice_id: None,
        charges: vec![],
        extra,
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: n.payment.clone(),
        collect_dues: false,
    };
    let out = billing::bill_for(tx, &bill, user_id, Some(clinic_id), is_admin, max_discount_pct, "laboratory").await?;
    update(tx, "lab_orders", &order_id, &[("invoice_id", V::T(Some(&out.invoice_id)))]).await?;
    Ok(Registered { order_id, order_no, bill: out })
}

/// The doctor's tests from Complete: one order for the visit, charged on the visit's bill.
pub(crate) async fn order_from_visit(tx: &mut Tx, encounter_id: &str, test_ids: &[String], urgent: bool, user_id: Option<&str>) -> Result<Option<String>> {
    if test_ids.is_empty() {
        return Ok(None);
    }
    let tests = orderable(tx, test_ids).await?;
    let (clinic_id, patient_id, doctor): (String, String, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, patient_id, practitioner_id FROM encounters WHERE id = ?")).bind(encounter_id).fetch_one(&mut *tx.tx).await?;
    let (id, _) = new_order(tx, &clinic_id, &patient_id, Some(encounter_id), "doctor", doctor.as_deref(), (None, None), urgent, None, &tests, user_id).await?;
    let charges: Vec<ChargeIn> = tests.iter().filter_map(|t| t.service_id.clone()).map(|service_id| ChargeIn { service_id, qty: 1 }).collect();
    encounters::add_charges(tx, encounter_id, &charges, user_id).await?;
    let draft: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM invoices WHERE encounter_id = ? AND status = 'draft' AND deleted_at IS NULL"))
        .bind(encounter_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    update(tx, "lab_orders", &id, &[("invoice_id", V::T(draft.as_deref()))]).await?;
    tell_desk(tx, &clinic_id, &tests, urgent).await?;
    Ok(Some(id))
}

async fn tell_desk(tx: &mut Tx, clinic_id: &str, tests: &[Test], urgent: bool) -> Result<()> {
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::LabTechnician),
            clinic_id: Some(clinic_id),
            kind: "lab.order",
            title: "New lab order".into(),
            body: tests.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", "),
            action_url: Some("/lab".into()),
            urgent,
        },
    )
    .await?;
    Ok(())
}

/// The tests of a health package, when it is billed: one order on that bill. `service_ids` are the package's services;
/// those that are not tests are left out.
pub(crate) async fn order_from_package(tx: &mut Tx, service_ids: &[String], clinic_id: &str, on: &super::packages::Billed<'_>) -> Result<()> {
    let mut ids: Vec<String> = Vec::new();
    for s in service_ids {
        let found: Option<String> =
            sqlx::query_scalar(&tx.sql("SELECT id FROM lab_tests WHERE service_id = ? AND deleted_at IS NULL")).bind(s).fetch_optional(&mut *tx.tx).await?;
        ids.extend(found);
    }
    if ids.is_empty() {
        return Ok(());
    }
    let tests = orderable(tx, &ids).await?;
    let doctor: Option<String> = match on.encounter_id {
        Some(e) => sqlx::query_scalar(&tx.sql("SELECT practitioner_id FROM encounters WHERE id = ?")).bind(e).fetch_one(&mut *tx.tx).await?,
        None => None,
    };
    let (id, _) =
        new_order(tx, clinic_id, on.patient_id, on.encounter_id, "package", doctor.as_deref(), (None, None), false, Some(on.name), &tests, Some(on.user_id))
            .await?;
    update(tx, "lab_orders", &id, &[("invoice_id", V::T(Some(on.invoice_id)))]).await?;
    tell_desk(tx, clinic_id, &tests, false).await
}

// ---------------------------------------------------------------- work queue

/// Work queue tabs (today's stages, without "doctor orders": the doctor picks catalog tests, so nothing to map).
pub const STAGES: [(&str, &str); 5] =
    [("collect", "Collect sample"), ("results", "Enter results"), ("verify", "Verify"), ("release", "Ready to give"), ("done", "Done today")];

fn stage_statuses(stage: &str) -> &'static [&'static str] {
    match stage {
        "collect" => &["registered"],
        "results" => &["collected", "in_process"],
        "verify" => &["to_verify"],
        "release" => &["verified"],
        _ => &["reported"],
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Card {
    pub id: String,
    pub order_no: String,
    pub status: String,
    pub priority: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub gender: Option<String>,
    #[serde(skip)]
    pub birth_date: Option<String>,
    #[sqlx(skip)]
    pub age: Option<i64>,
    pub doctor: Option<String>,
    pub tests: Option<String>,
    pub accession: Option<String>,
    pub created_at: i64,
}

const CARD: &str = "SELECT o.id, o.order_no, o.status, o.priority, p.id AS patient_id, p.full_name AS patient_name, p.mrn, p.gender, p.birth_date, \
    COALESCE(d.name, o.referring_doctor_name) AS doctor, \
    (SELECT MIN(s.accession_no) FROM specimens s WHERE s.lab_order_id = o.id AND s.status = 'collected' AND s.deleted_at IS NULL) AS accession, \
    CAST(NULL AS TEXT) AS tests, o.created_at \
    FROM lab_orders o JOIN patients p ON p.id = o.patient_id LEFT JOIN practitioners d ON d.id = o.requester_practitioner_id";

/// Counts per stage and the orders in one stage. `search` matches order no., accession (barcode), MRN, name, phone.
pub async fn worklist(db: &Db, stage: &str, search: Option<&str>) -> Result<(Vec<(String, i64)>, Vec<Card>)> {
    provision(db).await?;
    let day_start = day_start_ms();
    let mut counts = Vec::new();
    for (key, _) in STAGES {
        let statuses = stage_statuses(key);
        let marks = vec!["?"; statuses.len()].join(", ");
        let mut q = format!("SELECT CAST(COUNT(*) AS BIGINT) FROM lab_orders WHERE status IN ({marks}) AND deleted_at IS NULL");
        if key == "done" {
            q.push_str(" AND updated_at >= 0 AND registered_at >= ?");
        }
        let sql = db.sql(&q);
        let mut query = sqlx::query_scalar::<_, i64>(&sql);
        for s in statuses {
            query = query.bind(*s);
        }
        if key == "done" {
            query = query.bind(day_start);
        }
        counts.push((key.to_string(), query.fetch_one(db.pool()).await?));
    }
    let search = search.map(str::trim).filter(|s| !s.is_empty());
    let statuses = stage_statuses(stage);
    let marks = vec!["?"; statuses.len()].join(", ");
    let mut q = if search.is_some() {
        format!(
            "{CARD} WHERE o.deleted_at IS NULL AND o.status <> 'cancelled' AND (o.order_no = ? OR p.mrn = ? OR LOWER(p.full_name) LIKE ? OR p.phone_e164 LIKE ? \
             OR EXISTS (SELECT 1 FROM specimens s WHERE s.lab_order_id = o.id AND s.accession_no = ?))"
        )
    } else {
        format!("{CARD} WHERE o.deleted_at IS NULL AND o.status IN ({marks})")
    };
    if search.is_none() && stage == "done" {
        q.push_str(" AND o.registered_at >= ?");
    }
    q.push_str(" ORDER BY CASE WHEN o.priority = 'urgent' THEN 0 ELSE 1 END, o.created_at LIMIT 200");
    let sql = db.sql(&q);
    let mut query = sqlx::query_as::<_, Card>(&sql);
    if let Some(s) = search {
        let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        query = query
            .bind(s)
            .bind(s.to_uppercase())
            .bind(format!("%{}%", s.to_lowercase()))
            .bind(format!("%{}", if digits.is_empty() { "-" } else { &digits }))
            .bind(s.to_uppercase());
    } else {
        for s in statuses {
            query = query.bind(*s);
        }
        if stage == "done" {
            query = query.bind(day_start);
        }
    }
    let mut cards = query.fetch_all(db.pool()).await?;
    for c in &mut cards {
        c.age = c.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
        let names: Vec<String> = sqlx::query_scalar(
            &db.sql("SELECT display FROM lab_order_items WHERE lab_order_id = ? AND status <> 'cancelled' AND deleted_at IS NULL ORDER BY sort"),
        )
        .bind(&c.id)
        .fetch_all(db.pool())
        .await?;
        c.tests = Some(names.join(", "));
    }
    Ok((counts, cards))
}

// ---------------------------------------------------------------- one order

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub item_id: String,
    /// The ordered test or panel this row belongs to.
    pub group: String,
    pub test_id: String,
    pub name: String,
    pub unit: Option<String>,
    pub result_type: String,
    pub options: Vec<String>,
    pub decimals: i64,
    pub range: String,
    pub value: Option<String>,
    pub flag: Option<String>,
    pub flag_label: String,
    pub comment: Option<String>,
    /// none | entered | verified
    pub status: String,
    pub entered_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Specimen {
    pub id: String,
    pub accession_no: String,
    pub specimen_type: String,
    pub container: Option<String>,
    pub status: String,
    pub collected_at: i64,
    pub rejection_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Report {
    pub id: String,
    pub report_version: i64,
    pub status: String,
    pub conclusion: Option<String>,
    pub amendment_reason: Option<String>,
    pub released_at: i64,
    #[serde(skip)]
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Order {
    #[serde(flatten)]
    pub card: Card,
    pub source: String,
    pub encounter_id: Option<String>,
    pub clinical_notes: Option<String>,
    pub items: Vec<Item>,
    pub specimens: Vec<Specimen>,
    pub rows: Vec<Row>,
    pub reports: Vec<Report>,
    pub bill_total: Option<i64>,
    pub bill_balance: Option<i64>,
    pub bill_status: Option<String>,
    pub cancel_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Item {
    pub id: String,
    pub lab_test_id: String,
    pub display: String,
    pub status: String,
    pub price: i64,
}

struct Patient {
    sex: Option<String>,
    age_days: Option<i64>,
}

async fn patient_of(tx: &mut Tx, order_id: &str) -> Result<Patient> {
    let (gender, birth): (Option<String>, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT p.gender, p.birth_date FROM lab_orders o JOIN patients p ON p.id = o.patient_id WHERE o.id = ?"))
            .bind(order_id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or(StoreError::NotFound)?;
    Ok(Patient { sex: gender, age_days: birth.as_deref().and_then(|b| rules::days_between(b, &today())) })
}

#[derive(sqlx::FromRow)]
struct ResultRow {
    lab_order_item_id: String,
    lab_test_id: String,
    value_milli: Option<i64>,
    value_text: Option<String>,
    flag: Option<String>,
    comment: Option<String>,
    status: String,
    entered_by: Option<String>,
    ref_low: Option<i64>,
    ref_high: Option<i64>,
    ref_text: Option<String>,
}

async fn rows(tx: &mut Tx, order_id: &str) -> Result<Vec<Row>> {
    let items: Vec<Item> = sqlx::query_as(&tx.sql(
        "SELECT id, lab_test_id, display, status, price FROM lab_order_items WHERE lab_order_id = ? AND status <> 'cancelled' AND deleted_at IS NULL ORDER BY sort",
    ))
    .bind(order_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let results: Vec<ResultRow> = sqlx::query_as(&tx.sql(
        "SELECT r.lab_order_item_id, r.lab_test_id, r.value_milli, r.value_text, r.flag, r.comment, r.status, u.name AS entered_by, r.ref_low, r.ref_high, r.ref_text FROM lab_results r \
         LEFT JOIN users u ON u.id = r.entered_by WHERE r.lab_order_id = ? AND r.deleted_at IS NULL",
    ))
    .bind(order_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let who = patient_of(tx, order_id).await?;
    // Verified or given: a test put in the panel since is not missing here.
    let done = matches!(status_of(tx, order_id).await?.as_str(), "verified" | "reported");
    let mut out = Vec::new();
    for item in items {
        let ordered = test_by_id(tx, &item.lab_test_id).await?;
        let mut tests = parts(tx, &ordered).await?;
        // A test taken out of the panel since keeps the result it has here.
        for r in results.iter().filter(|r| r.lab_order_item_id == item.id) {
            if !tests.iter().any(|t| t.id == r.lab_test_id) {
                tests.push(test_by_id(tx, &r.lab_test_id).await?);
            }
        }
        if done {
            tests.retain(|t| results.iter().any(|r| r.lab_order_item_id == item.id && r.lab_test_id == t.id));
        }
        for t in tests {
            let found = results.iter().find(|r| r.lab_order_item_id == item.id && r.lab_test_id == t.id);
            // A result keeps the normal values it was entered with.
            let range = match found {
                Some(r) => {
                    let kept = Range { low: r.ref_low, high: r.ref_high, text: r.ref_text.clone(), ..Default::default() };
                    rules::range_text(&kept, t.decimals as u32)
                }
                None => {
                    let rs = ranges(tx, &t.id).await?;
                    rules::pick_range(&rs, who.sex.as_deref(), who.age_days).map(|r| rules::range_text(r, t.decimals as u32)).unwrap_or_default()
                }
            };
            let value = found.and_then(|r| match (r.value_milli, &r.value_text) {
                (Some(m), _) => Some(rules::show_milli(m, t.decimals as u32)),
                (None, Some(text)) => Some(text.clone()),
                _ => None,
            });
            let flag = found.and_then(|r| r.flag.clone());
            out.push(Row {
                item_id: item.id.clone(),
                group: ordered.name.clone(),
                test_id: t.id.clone(),
                name: t.name.clone(),
                unit: t.unit.clone(),
                result_type: t.result_type.clone(),
                options: t.option_list(),
                decimals: t.decimals,
                range,
                value,
                flag_label: flag.as_deref().map(rules::flag_label).unwrap_or("").to_string(),
                flag,
                comment: found.and_then(|r| r.comment.clone()),
                status: found.map(|r| r.status.clone()).unwrap_or_else(|| "none".into()),
                entered_by: found.and_then(|r| r.entered_by.clone()),
            });
        }
    }
    Ok(out)
}

pub async fn order(db: &Db, id: &str) -> Result<Order> {
    let mut tx = db.begin().await?;
    let out = order_in(&mut tx, id).await?;
    tx.commit().await?;
    Ok(out)
}

async fn order_in(tx: &mut Tx, id: &str) -> Result<Order> {
    let mut card: Card = sqlx::query_as(&tx.sql(&format!("{CARD} WHERE o.id = ? AND o.deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
    card.age = card.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
    let (source, encounter_id, clinical_notes, invoice_id): (String, Option<String>, Option<String>, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT source, encounter_id, clinical_notes, invoice_id FROM lab_orders WHERE id = ?")).bind(id).fetch_one(&mut *tx.tx).await?;
    let items: Vec<Item> = sqlx::query_as(
        &tx.sql("SELECT id, lab_test_id, display, status, price FROM lab_order_items WHERE lab_order_id = ? AND deleted_at IS NULL ORDER BY sort"),
    )
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    card.tests = Some(items.iter().filter(|i| i.status != "cancelled").map(|i| i.display.clone()).collect::<Vec<_>>().join(", "));
    let specimens: Vec<Specimen> = sqlx::query_as(&tx.sql(
        "SELECT id, accession_no, specimen_type, container, status, collected_at, rejection_reason FROM specimens WHERE lab_order_id = ? AND deleted_at IS NULL ORDER BY collected_at",
    ))
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let reports: Vec<Report> = sqlx::query_as(&tx.sql(
        "SELECT id, report_version, status, conclusion, amendment_reason, released_at, snapshot FROM lab_reports WHERE lab_order_id = ? AND deleted_at IS NULL ORDER BY report_version DESC",
    ))
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let mut bill: Option<(i64, i64, String)> = match &invoice_id {
        Some(inv) => sqlx::query_as(&tx.sql("SELECT total, balance, status FROM invoices WHERE id = ?")).bind(inv).fetch_optional(&mut *tx.tx).await?,
        None => None,
    };
    // A visit's bill not made yet (still a draft at reception): its lines so far.
    if let (Some(b), Some(inv)) = (bill.as_mut(), &invoice_id)
        && b.2 == "draft"
    {
        let sum: i64 = sqlx::query_scalar(
            &tx.sql("SELECT CAST(COALESCE(SUM(unit_price * quantity), 0) AS BIGINT) FROM invoice_items WHERE invoice_id = ? AND deleted_at IS NULL"),
        )
        .bind(inv)
        .fetch_one(&mut *tx.tx)
        .await?;
        *b = (sum, sum, "draft".into());
    }
    let rows = rows(tx, id).await?;
    let cancel_reason: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT cancel_reason FROM lab_orders WHERE id = ?")).bind(id).fetch_one(&mut *tx.tx).await?;
    Ok(Order {
        card,
        source,
        encounter_id,
        clinical_notes,
        items,
        specimens,
        rows,
        reports,
        bill_total: bill.as_ref().map(|b| b.0),
        bill_balance: bill.as_ref().map(|b| b.1),
        bill_status: bill.map(|b| b.2),
        cancel_reason,
    })
}

async fn status_of(tx: &mut Tx, id: &str) -> Result<String> {
    sqlx::query_scalar(&tx.sql("SELECT status FROM lab_orders WHERE id = ? AND deleted_at IS NULL"))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)
}

// ---------------------------------------------------------------- sample

/// Cancel the tests that wait for a sample (reason required). Their bill lines stay for billing to refund or void.
pub async fn cancel(db: &Db, order_id: &str, reason: &str) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the tests are cancelled".into()));
    }
    let mut tx = db.begin().await?;
    cancel_in(&mut tx, order_id, reason).await?;
    tx.commit().await
}

pub(crate) async fn cancel_in(tx: &mut Tx, order_id: &str, reason: &str) -> Result<()> {
    if status_of(tx, order_id).await? != "registered" {
        return Err(StoreError::Conflict("The sample is taken already. Reject the sample first.".into()));
    }
    let q = tx.sql("SELECT id, status FROM lab_order_items WHERE lab_order_id = ? AND status <> 'cancelled' AND deleted_at IS NULL");
    let items: Vec<(String, String)> = sqlx::query_as(&q).bind(order_id).fetch_all(&mut *tx.tx).await?;
    for (id, _) in items.iter().filter(|i| i.1 == "pending") {
        update(tx, "lab_order_items", id, &[("status", V::T(Some("cancelled")))]).await?;
    }
    // After one rejected tube, the tests of the other tubes go on.
    let status = if items.iter().all(|i| i.1 == "pending") { "cancelled" } else { "collected" };
    update(tx, "lab_orders", order_id, &[("status", V::T(Some(status))), ("cancel_reason", V::T(Some(reason)))]).await
}

/// Collect samples for the pending tests: one specimen (with its accession number / barcode) per type + container.
pub async fn collect(db: &Db, order_id: &str, user_id: Option<&str>) -> Result<Vec<Specimen>> {
    let mut tx = db.begin().await?;
    let status = status_of(&mut tx, order_id).await?;
    if !matches!(status.as_str(), "registered" | "collected" | "in_process") {
        return Err(StoreError::Conflict("Samples are already done for this order".into()));
    }
    let clinic_id: String = sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM lab_orders WHERE id = ?")).bind(order_id).fetch_one(&mut *tx.tx).await?;
    let pending: Vec<(String, String, Option<String>)> = sqlx::query_as(&tx.sql(
        "SELECT i.id, t.specimen_type, t.container FROM lab_order_items i JOIN lab_tests t ON t.id = i.lab_test_id \
         WHERE i.lab_order_id = ? AND i.status = 'pending' AND i.deleted_at IS NULL ORDER BY i.sort",
    ))
    .bind(order_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    if pending.is_empty() {
        return Err(StoreError::Conflict("No tests are waiting for a sample".into()));
    }
    super::pay_first::check(&mut tx, "lab_sample", order_id).await?;
    let mut made: BTreeMap<(String, Option<String>), String> = BTreeMap::new();
    for (item, kind, container) in pending {
        let key = (kind.clone(), container.clone());
        let specimen = match made.get(&key) {
            Some(s) => s.clone(),
            None => {
                let id = new_id();
                let acc = tx.issue_number(numbering::ACCESSION, &clinic_id).await?;
                insert(
                    &mut tx,
                    "specimens",
                    &id,
                    &[
                        ("clinic_id", V::T(Some(&clinic_id))),
                        ("lab_order_id", V::T(Some(order_id))),
                        ("accession_no", V::T(Some(&acc))),
                        ("specimen_type", V::T(Some(&kind))),
                        ("container", V::T(container.as_deref())),
                        ("status", V::T(Some("collected"))),
                        ("collected_at", V::N(Some(now_ms()))),
                        ("collected_by", V::T(user_id)),
                        ("rejected_at", V::N(None)),
                        ("rejection_reason", V::T(None)),
                    ],
                )
                .await?;
                made.insert(key, id.clone());
                id
            }
        };
        update(&mut tx, "lab_order_items", &item, &[("specimen_id", V::T(Some(&specimen))), ("status", V::T(Some("collected")))]).await?;
    }
    if status == "registered" {
        update(&mut tx, "lab_orders", order_id, &[("status", V::T(Some("collected")))]).await?;
    }
    let out = order_in(&mut tx, order_id).await?.specimens;
    tx.commit().await?;
    Ok(out)
}

/// Reject a sample (haemolysed, clotted…): its tests wait for a new sample and their results are cleared.
pub async fn reject(db: &Db, specimen_id: &str, reason: &str, user_id: Option<&str>) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the sample is rejected".into()));
    }
    let mut tx = db.begin().await?;
    let (order_id, status): (String, String) = sqlx::query_as(&tx.sql("SELECT lab_order_id, status FROM specimens WHERE id = ? AND deleted_at IS NULL"))
        .bind(specimen_id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
    if status != "collected" {
        return Err(StoreError::Conflict("This sample is already rejected".into()));
    }
    if !matches!(status_of(&mut tx, &order_id).await?.as_str(), "collected" | "in_process" | "to_verify") {
        return Err(StoreError::Conflict("Results are already verified; amend the report instead".into()));
    }
    let _ = user_id;
    update(
        &mut tx,
        "specimens",
        specimen_id,
        &[("status", V::T(Some("rejected"))), ("rejected_at", V::N(Some(now_ms()))), ("rejection_reason", V::T(Some(reason)))],
    )
    .await?;
    let items: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM lab_order_items WHERE specimen_id = ? AND deleted_at IS NULL"))
        .bind(specimen_id)
        .fetch_all(&mut *tx.tx)
        .await?;
    for item in &items {
        update(&mut tx, "lab_order_items", item, &[("specimen_id", V::T(None)), ("status", V::T(Some("pending")))]).await?;
        let results: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM lab_results WHERE lab_order_item_id = ? AND deleted_at IS NULL"))
            .bind(item)
            .fetch_all(&mut *tx.tx)
            .await?;
        for r in results {
            update(&mut tx, "lab_results", &r, &[("deleted_at", V::N(Some(now_ms())))]).await?;
        }
    }
    update(&mut tx, "lab_orders", &order_id, &[("status", V::T(Some("registered")))]).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- results

#[derive(Debug, Clone, Deserialize)]
pub struct ResultIn {
    pub item_id: String,
    pub test_id: String,
    /// As typed; empty clears it.
    pub value: String,
    #[serde(default)]
    pub comment: Option<String>,
}

/// Save typed results; flags from the patient's range. A critical value tells the doctor at once. When every row has
/// a value the order goes to Verify.
pub async fn save_results(db: &Db, order_id: &str, values: &[ResultIn], user_id: Option<&str>) -> Result<Order> {
    let mut tx = db.begin().await?;
    let status = status_of(&mut tx, order_id).await?;
    if !matches!(status.as_str(), "collected" | "in_process" | "to_verify") {
        return Err(StoreError::Conflict(match status.as_str() {
            "registered" => "Collect the sample first".into(),
            _ => "Results are verified; amend the report to change them".into(),
        }));
    }
    let who = patient_of(&mut tx, order_id).await?;
    let mut critical = Vec::new();
    for v in values {
        let item_ok: Option<String> =
            sqlx::query_scalar(&tx.sql("SELECT status FROM lab_order_items WHERE id = ? AND lab_order_id = ? AND deleted_at IS NULL"))
                .bind(&v.item_id)
                .bind(order_id)
                .fetch_optional(&mut *tx.tx)
                .await?;
        match item_ok.as_deref() {
            Some("collected") => {}
            Some(_) => return Err(StoreError::Invalid("That test has no sample yet".into())),
            None => return Err(StoreError::NotFound),
        }
        let t = test_by_id(&mut tx, &v.test_id).await?;
        let existing: Option<(String, String)> =
            sqlx::query_as(&tx.sql("SELECT id, status FROM lab_results WHERE lab_order_item_id = ? AND lab_test_id = ? AND deleted_at IS NULL"))
                .bind(&v.item_id)
                .bind(&v.test_id)
                .fetch_optional(&mut *tx.tx)
                .await?;
        if existing.as_ref().is_some_and(|e| e.1 == "verified") {
            return Err(StoreError::Conflict(format!("{} is verified; amend the report to change it", t.name)));
        }
        let typed = v.value.trim();
        if typed.is_empty() {
            if let Some((id, _)) = existing {
                update(&mut tx, "lab_results", &id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
            }
            continue;
        }
        let rs = ranges(&mut tx, &t.id).await?;
        let range = rules::pick_range(&rs, who.sex.as_deref(), who.age_days).cloned();
        let (milli, text, flag) = match t.result_type.as_str() {
            "numeric" => {
                let m = rules::parse_milli(typed, t.decimals as u32)
                    .ok_or_else(|| StoreError::Invalid(format!("{}: type a number with at most {} decimal places", t.name, t.decimals)))?;
                (Some(m), None, rules::flag_number(m, range.as_ref(), t.critical_low, t.critical_high))
            }
            "select" => {
                let opts = t.option_list();
                let pick = opts
                    .iter()
                    .find(|o| o.eq_ignore_ascii_case(typed))
                    .cloned()
                    .ok_or_else(|| StoreError::Invalid(format!("{}: pick one of the choices", t.name)))?;
                let flag = rules::flag_text(&pick, range.as_ref());
                (None, Some(pick), flag)
            }
            _ => (None, Some(typed.to_string()), rules::flag_text(typed, range.as_ref())),
        };
        if rules::is_critical(flag) {
            critical.push(format!("{} {}{}", t.name, typed, t.unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default()));
        }
        let comment = v.comment.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let cols = [
            ("value_milli", V::N(milli)),
            ("value_text", V::T(text.as_deref())),
            ("unit", V::T(t.unit.as_deref())),
            ("ref_low", V::N(range.as_ref().and_then(|r| r.low))),
            ("ref_high", V::N(range.as_ref().and_then(|r| r.high))),
            ("ref_text", V::T(range.as_ref().and_then(|r| r.text.as_deref()))),
            ("flag", V::T(Some(flag))),
            ("comment", V::T(comment)),
            ("status", V::T(Some("entered"))),
            ("entered_by", V::T(user_id)),
            ("entered_at", V::N(Some(now_ms()))),
            ("verified_by", V::T(None)),
            ("verified_at", V::N(None)),
        ];
        match existing {
            Some((id, _)) => update(&mut tx, "lab_results", &id, &cols).await?,
            None => {
                let mut all =
                    vec![("lab_order_id", V::T(Some(order_id))), ("lab_order_item_id", V::T(Some(&v.item_id))), ("lab_test_id", V::T(Some(&v.test_id)))];
                all.extend(cols);
                insert(&mut tx, "lab_results", &new_id(), &all).await?
            }
        }
    }
    let rows = rows(&mut tx, order_id).await?;
    let all_done = !rows.is_empty() && rows.iter().all(|r| r.value.is_some());
    let next = if all_done { "to_verify" } else { "in_process" };
    if next != status {
        update(&mut tx, "lab_orders", order_id, &[("status", V::T(Some(next)))]).await?;
    }
    if !critical.is_empty() {
        tell_doctor(&mut tx, order_id, "lab.critical", "Critical lab result", critical.join(", "), true).await?;
    }
    let out = order_in(&mut tx, order_id).await?;
    tx.commit().await?;
    Ok(out)
}

/// The requesting doctor (their login), and everyone who verifies when it is urgent.
async fn tell_doctor(tx: &mut Tx, order_id: &str, kind: &str, title: &str, body: String, urgent: bool) -> Result<()> {
    let (clinic_id, user, patient): (String, Option<String>, String) = sqlx::query_as(&tx.sql(
        "SELECT o.clinic_id, d.user_id, p.full_name FROM lab_orders o JOIN patients p ON p.id = o.patient_id \
         LEFT JOIN practitioners d ON d.id = o.requester_practitioner_id WHERE o.id = ?",
    ))
    .bind(order_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    let body = format!("{patient}: {body}");
    if let Some(u) = &user {
        notifications::notify(
            tx,
            New { to: To::User(u), clinic_id: Some(&clinic_id), kind, title: title.into(), body: body.clone(), action_url: Some("/consult".into()), urgent },
        )
        .await?;
    }
    if urgent {
        notifications::notify(
            tx,
            New { to: To::Role(Role::LabManager), clinic_id: Some(&clinic_id), kind, title: title.into(), body, action_url: Some("/lab".into()), urgent },
        )
        .await?;
    }
    Ok(())
}

const SECOND: &str = "lab.require_second_verifier";

/// Must someone else verify what a person typed? A lab with one technician turns this off.
pub async fn second_verifier(db: &Db) -> Result<bool> {
    let mut tx = db.begin().await?;
    let v = tx.setting(SECOND).await?;
    tx.rollback().await?;
    Ok(v.is_none_or(|v| v != "0"))
}

pub async fn set_second_verifier(db: &Db, on: bool) -> Result<()> {
    let mut tx = db.begin().await?;
    tx.set_setting(SECOND, if on { "1" } else { "0" }).await?;
    tx.commit().await
}

/// Verify every entered result. With "second verifier" on (the default), the person who typed a value cannot verify it.
pub async fn verify(db: &Db, order_id: &str, user_id: &str) -> Result<Order> {
    let mut tx = db.begin().await?;
    if status_of(&mut tx, order_id).await? != "to_verify" {
        return Err(StoreError::Conflict("Enter every result before verifying".into()));
    }
    let second = tx.setting(SECOND).await?.is_none_or(|v| v != "0");
    let entered: Vec<(String, Option<String>)> =
        sqlx::query_as(&tx.sql("SELECT id, entered_by FROM lab_results WHERE lab_order_id = ? AND status = 'entered' AND deleted_at IS NULL"))
            .bind(order_id)
            .fetch_all(&mut *tx.tx)
            .await?;
    if second && entered.iter().any(|(_, by)| by.as_deref() == Some(user_id)) {
        return Err(StoreError::Conflict("Someone else must verify results you entered".into()));
    }
    for (id, _) in &entered {
        update(&mut tx, "lab_results", id, &[("status", V::T(Some("verified"))), ("verified_by", V::T(Some(user_id))), ("verified_at", V::N(Some(now_ms())))])
            .await?;
    }
    update(&mut tx, "lab_orders", order_id, &[("status", V::T(Some("verified")))]).await?;
    let out = order_in(&mut tx, order_id).await?;
    tx.commit().await?;
    Ok(out)
}

/// Give the report: what is printed is frozen (version 1), the doctor is told.
pub async fn release(db: &Db, order_id: &str, conclusion: Option<&str>, user_id: Option<&str>) -> Result<Report> {
    let mut tx = db.begin().await?;
    if status_of(&mut tx, order_id).await? != "verified" {
        return Err(StoreError::Conflict("Verify the results before giving the report".into()));
    }
    super::pay_first::check(&mut tx, "lab_report", order_id).await?;
    let report = new_report(&mut tx, order_id, conclusion, None, user_id).await?;
    update(&mut tx, "lab_orders", order_id, &[("status", V::T(Some("reported")))]).await?;
    let abnormal = report_abnormal(&mut tx, order_id).await?;
    tell_doctor(&mut tx, order_id, "lab.report", "Lab report ready", if abnormal.is_empty() { "All within range".into() } else { abnormal }, false).await?;
    let (patient, clinic, no): (String, String, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT patient_id, clinic_id, order_no FROM lab_orders WHERE id = ?")).bind(order_id).fetch_one(&mut *tx.tx).await?;
    super::patient_messages::tell(
        &mut tx,
        super::patient_messages::Tell {
            event: "lab.report_released",
            patient_id: &patient,
            clinic_id: Some(&clinic),
            detail: no.map(|n| format!("lab order {n}")).unwrap_or_else(|| "your lab tests".into()),
            key: order_id.to_owned(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(report)
}

async fn report_abnormal(tx: &mut Tx, order_id: &str) -> Result<String> {
    Ok(rows(tx, order_id)
        .await?
        .into_iter()
        .filter(|r| r.flag.as_deref().is_some_and(|f| f != "N"))
        .map(|r| format!("{} {} {}", r.name, r.value.unwrap_or_default(), r.flag.unwrap_or_default()))
        .collect::<Vec<_>>()
        .join(", "))
}

async fn new_report(tx: &mut Tx, order_id: &str, conclusion: Option<&str>, reason: Option<&str>, user_id: Option<&str>) -> Result<Report> {
    let o = order_in(tx, order_id).await?;
    let version: i64 = sqlx::query_scalar::<_, i64>(&tx.sql("SELECT CAST(COALESCE(MAX(report_version), 0) AS BIGINT) FROM lab_reports WHERE lab_order_id = ?"))
        .bind(order_id)
        .fetch_one(&mut *tx.tx)
        .await?
        + 1;
    let snapshot = json!({
        "order_no": o.card.order_no, "patient": o.card.patient_name, "mrn": o.card.mrn, "age": o.card.age, "gender": o.card.gender,
        "doctor": o.card.doctor, "specimens": o.specimens, "rows": o.rows, "conclusion": conclusion,
    });
    let clinic_id: String = sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM lab_orders WHERE id = ?")).bind(order_id).fetch_one(&mut *tx.tx).await?;
    let id = new_id();
    let now = now_ms();
    let conclusion = conclusion.map(str::trim).filter(|c| !c.is_empty());
    insert(
        tx,
        "lab_reports",
        &id,
        &[
            ("clinic_id", V::T(Some(&clinic_id))),
            ("lab_order_id", V::T(Some(order_id))),
            ("patient_id", V::T(Some(&o.card.patient_id))),
            ("report_version", V::N(Some(version))),
            ("status", V::T(Some(if version > 1 { "amended" } else { "final" }))),
            ("conclusion", V::T(conclusion)),
            ("snapshot", V::T(Some(&snapshot.to_string()))),
            ("amendment_reason", V::T(reason)),
            ("superseded_by_id", V::T(None)),
            ("released_at", V::N(Some(now))),
            ("released_by", V::T(user_id)),
        ],
    )
    .await?;
    Ok(Report {
        id,
        report_version: version,
        status: if version > 1 { "amended" } else { "final" }.into(),
        conclusion: conclusion.map(String::from),
        amendment_reason: reason.map(String::from),
        released_at: now,
        snapshot: snapshot.to_string(),
    })
}

/// Change released results: values are re-entered and verified by the person amending, a new report version is
/// given and the old one is kept as superseded.
pub async fn amend(db: &Db, order_id: &str, values: &[ResultIn], reason: &str, user_id: &str) -> Result<Report> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the report is changed".into()));
    }
    let mut tx = db.begin().await?;
    if status_of(&mut tx, order_id).await? != "reported" {
        return Err(StoreError::Conflict("Only a given report can be amended".into()));
    }
    for v in values {
        let t = test_by_id(&mut tx, &v.test_id).await?;
        // Judged by the normal values the result was entered with, also when the list has changed since.
        type Kept = (String, Option<i64>, Option<i64>, Option<String>);
        let (id, low, high, expected): Kept = sqlx::query_as(
            &tx.sql("SELECT id, ref_low, ref_high, ref_text FROM lab_results WHERE lab_order_item_id = ? AND lab_test_id = ? AND lab_order_id = ? AND deleted_at IS NULL"),
        )
        .bind(&v.item_id)
        .bind(&v.test_id)
        .bind(order_id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
        let range = Some(Range { low, high, text: expected, ..Default::default() });
        let typed = v.value.trim();
        let (milli, text, flag) = if t.result_type == "numeric" {
            let m = rules::parse_milli(typed, t.decimals as u32).ok_or_else(|| StoreError::Invalid(format!("{}: type a number", t.name)))?;
            (Some(m), None, rules::flag_number(m, range.as_ref(), t.critical_low, t.critical_high))
        } else {
            (None, Some(typed.to_string()), rules::flag_text(typed, range.as_ref()))
        };
        let now = now_ms();
        update(
            &mut tx,
            "lab_results",
            &id,
            &[
                ("value_milli", V::N(milli)),
                ("value_text", V::T(text.as_deref())),
                ("flag", V::T(Some(flag))),
                ("entered_by", V::T(Some(user_id))),
                ("entered_at", V::N(Some(now))),
                ("verified_by", V::T(Some(user_id))),
                ("verified_at", V::N(Some(now))),
            ],
        )
        .await?;
    }
    let old: Option<(String, Option<String>)> = sqlx::query_as(&tx.sql(
        "SELECT id, conclusion FROM lab_reports WHERE lab_order_id = ? AND status IN ('final', 'amended') AND deleted_at IS NULL ORDER BY report_version DESC LIMIT 1",
    ))
    .bind(order_id)
    .fetch_optional(&mut *tx.tx)
    .await?;
    let report = new_report(&mut tx, order_id, old.as_ref().and_then(|o| o.1.as_deref()), Some(reason), Some(user_id)).await?;
    if let Some((old_id, _)) = old {
        update(&mut tx, "lab_reports", &old_id, &[("status", V::T(Some("superseded"))), ("superseded_by_id", V::T(Some(&report.id)))]).await?;
    }
    tell_doctor(&mut tx, order_id, "lab.amended", "Lab report changed", reason.to_string(), false).await?;
    tx.commit().await?;
    Ok(report)
}

/// Everything the printed report needs: the clinic's head, the frozen snapshot, who gave it and which version.
pub async fn printed(db: &Db, report_id: &str) -> Result<Value> {
    let (r, snapshot) = report_snapshot(db, report_id).await?;
    let (clinic, by): (String, Option<String>) =
        sqlx::query_as(&db.sql("SELECT r.clinic_id, u.name FROM lab_reports r LEFT JOIN users u ON u.id = r.released_by WHERE r.id = ?"))
            .bind(report_id)
            .fetch_one(db.pool())
            .await?;
    Ok(json!({
        "letterhead": super::clinical::clinic_head(db, &clinic).await?, "snapshot": snapshot, "given_at": r.released_at, "given_by": by,
        "version": r.report_version, "reason": r.amendment_reason, "replaced": r.status == "superseded",
    }))
}

/// A given report as printed (its frozen snapshot).
pub async fn report_snapshot(db: &Db, report_id: &str) -> Result<(Report, Value)> {
    let r: Report = sqlx::query_as(
        &db.sql("SELECT id, report_version, status, conclusion, amendment_reason, released_at, snapshot FROM lab_reports WHERE id = ? AND deleted_at IS NULL"),
    )
    .bind(report_id)
    .fetch_optional(db.pool())
    .await?
    .ok_or(StoreError::NotFound)?;
    let v = serde_json::from_str(&r.snapshot).unwrap_or(Value::Null);
    Ok((r, v))
}

// ---------------------------------------------------------------- for the doctor

/// A patient's lab work for the consultation: given reports (newest first) with their out-of-range values, and
/// orders still in the lab.
#[derive(Debug, Clone, Serialize)]
pub struct PatientLab {
    pub order_id: String,
    pub order_no: String,
    pub day: String,
    pub status: String,
    pub tests: String,
    /// "Blood sugar 168 H, HbA1c 7.9 H" once given.
    pub abnormal: Option<String>,
    pub report_id: Option<String>,
}

pub async fn of_patient(db: &Db, patient_id: &str, limit: i64) -> Result<Vec<PatientLab>> {
    let orders: Vec<(String, String, i64, String)> = sqlx::query_as(&db.sql(
        "SELECT id, order_no, created_at, status FROM lab_orders WHERE patient_id = ? AND status <> 'cancelled' AND deleted_at IS NULL ORDER BY created_at DESC LIMIT ?",
    ))
    .bind(patient_id)
    .bind(limit)
    .fetch_all(db.pool())
    .await?;
    let mut tx = db.begin().await?;
    let mut out = Vec::new();
    for (id, no, at, status) in orders {
        let names: Vec<String> = sqlx::query_scalar(
            &tx.sql("SELECT display FROM lab_order_items WHERE lab_order_id = ? AND status <> 'cancelled' AND deleted_at IS NULL ORDER BY sort"),
        )
        .bind(&id)
        .fetch_all(&mut *tx.tx)
        .await?;
        let report: Option<String> = sqlx::query_scalar(&tx.sql(
            "SELECT id FROM lab_reports WHERE lab_order_id = ? AND status IN ('final', 'amended') AND deleted_at IS NULL ORDER BY report_version DESC LIMIT 1",
        ))
        .bind(&id)
        .fetch_optional(&mut *tx.tx)
        .await?;
        let abnormal = if status == "reported" { Some(report_abnormal(&mut tx, &id).await?) } else { None };
        out.push(PatientLab { order_id: id, order_no: no, day: crate::db::day_of(at), status, tests: names.join(", "), abnormal, report_id: report });
    }
    tx.commit().await?;
    Ok(out)
}
