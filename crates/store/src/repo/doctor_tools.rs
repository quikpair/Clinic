//! What saves a doctor typing (mock-up doctor-tools.html): their own favourite prescriptions, the company's order sets
//! and extra forms for the note. All only suggest: nothing is ordered until the doctor completes the visit.

use super::encounters::MedicineIn;
use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn name_of(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 120 {
        return Err(StoreError::Invalid("Give it a name, up to 120 letters".into()));
    }
    Ok(n.to_owned())
}

fn text(v: &impl Serialize) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

// ---------------------------------------------------------------- favourites

#[derive(Debug, Clone, Serialize)]
pub struct Favourite {
    pub id: String,
    pub name: String,
    pub items: Vec<MedicineIn>,
}

pub async fn favourites(db: &Db, user: &str) -> Result<Vec<Favourite>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as(&db.sql("SELECT id, name, items FROM prescription_favourites WHERE user_id = ? AND deleted_at IS NULL ORDER BY name, id"))
            .bind(user)
            .fetch_all(db.pool())
            .await?;
    Ok(rows.into_iter().map(|(id, name, items)| Favourite { id, name, items: serde_json::from_str(&items).unwrap_or_default() }).collect())
}

/// Saved under a name; the same name again replaces it.
pub async fn save_favourite(db: &Db, user: &str, name: &str, items: &[MedicineIn]) -> Result<Vec<Favourite>> {
    let name = name_of(name)?;
    if items.is_empty() || items.len() > 30 || items.iter().any(|m| m.medicine_name.trim().is_empty()) {
        return Err(StoreError::Invalid("A favourite has 1 to 30 medicines".into()));
    }
    let json = text(&items);
    let mut tx = db.begin().await?;
    let have: Option<String> = sqlx::query_scalar(
        &tx.sql("SELECT id FROM prescription_favourites WHERE user_id = ? AND LOWER(name) = LOWER(?) AND deleted_at IS NULL ORDER BY id LIMIT 1"),
    )
    .bind(user)
    .bind(&name)
    .fetch_optional(&mut *tx.tx)
    .await?;
    let cols = [("user_id", V::T(Some(user))), ("name", V::T(Some(&name))), ("items", V::T(Some(&json)))];
    match have {
        Some(id) => update(&mut tx, "prescription_favourites", &id, &cols).await?,
        None => {
            let [a, b, c] = cols;
            insert(&mut tx, "prescription_favourites", &new_id(), &[a, b, c, ("created_at", V::N(Some(now_ms())))]).await?
        }
    }
    tx.commit().await?;
    favourites(db, user).await
}

/// Only one's own.
pub async fn remove_favourite(db: &Db, user: &str, id: &str) -> Result<Vec<Favourite>> {
    let mut tx = db.begin().await?;
    let mine: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM prescription_favourites WHERE id = ? AND user_id = ? AND deleted_at IS NULL"))
        .bind(id)
        .bind(user)
        .fetch_optional(&mut *tx.tx)
        .await?;
    mine.ok_or(StoreError::NotFound)?;
    update(&mut tx, "prescription_favourites", id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await?;
    favourites(db, user).await
}

// ---------------------------------------------------------------- order sets

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Item {
    /// lab, scan, medicine or advice.
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub morning: i64,
    #[serde(default)]
    pub noon: i64,
    #[serde(default)]
    pub night: i64,
    #[serde(default)]
    pub days: i64,
    #[serde(default)]
    pub instructions: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrderSet {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub speciality: Option<String>,
    pub items: Vec<Item>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Field {
    pub label: String,
    /// text, number, yes_no or choice.
    pub kind: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Form {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub speciality: Option<String>,
    pub fields: Vec<Field>,
    pub is_active: bool,
}

type Row = (String, String, Option<String>, String, i64);

async fn rows(db: &Db, table: &str, body: &str, all: bool) -> Result<Vec<Row>> {
    let only = if all { "" } else { " AND is_active = 1" };
    Ok(sqlx::query_as(&db.sql(&format!("SELECT id, name, speciality, {body}, is_active FROM {table} WHERE deleted_at IS NULL{only} ORDER BY name, id")))
        .fetch_all(db.pool())
        .await?)
}

pub async fn order_sets(db: &Db, all: bool) -> Result<Vec<OrderSet>> {
    Ok(rows(db, "order_sets", "items", all)
        .await?
        .into_iter()
        .map(|(id, name, speciality, items, on)| OrderSet { id, name, speciality, items: serde_json::from_str(&items).unwrap_or_default(), is_active: on == 1 })
        .collect())
}

pub async fn forms(db: &Db, all: bool) -> Result<Vec<Form>> {
    Ok(rows(db, "form_templates", "fields", all)
        .await?
        .into_iter()
        .map(|(id, name, speciality, fields, on)| Form { id, name, speciality, fields: serde_json::from_str(&fields).unwrap_or_default(), is_active: on == 1 })
        .collect())
}

/// Add (`id` None) or change one; the name must be free.
#[allow(clippy::too_many_arguments)]
async fn put(tx: &mut Tx, table: &str, body: &str, id: Option<&str>, name: &str, speciality: Option<&str>, json: &str, on: bool) -> Result<String> {
    let name = name_of(name)?;
    let same: Option<String> =
        sqlx::query_scalar(&tx.sql(&format!("SELECT id FROM {table} WHERE LOWER(name) = LOWER(?) AND id <> ? AND deleted_at IS NULL LIMIT 1")))
            .bind(&name)
            .bind(id.unwrap_or(""))
            .fetch_optional(&mut *tx.tx)
            .await?;
    if same.is_some() {
        return Err(StoreError::Conflict(format!("There is already one called {name}")));
    }
    let speciality = speciality.map(str::trim).filter(|s| !s.is_empty());
    let cols = vec![("name", V::T(Some(&name))), ("speciality", V::T(speciality)), (body, V::T(Some(json))), ("is_active", V::N(Some(i64::from(on))))];
    match id {
        Some(id) => {
            let have: Option<String> = sqlx::query_scalar(&tx.sql(&format!("SELECT id FROM {table} WHERE id = ? AND deleted_at IS NULL")))
                .bind(id)
                .fetch_optional(&mut *tx.tx)
                .await?;
            have.ok_or(StoreError::NotFound)?;
            update(tx, table, id, &cols).await?;
            Ok(id.to_owned())
        }
        None => {
            let id = new_id();
            let mut cols = cols;
            cols.push(("created_at", V::N(Some(now_ms()))));
            insert(tx, table, &id, &cols).await?;
            Ok(id)
        }
    }
}

pub async fn save_order_set(db: &Db, id: Option<&str>, s: &OrderSet) -> Result<Vec<OrderSet>> {
    let mut items = s.items.clone();
    items.iter_mut().for_each(|i| i.name = i.name.trim().to_owned());
    let bad = |i: &Item| {
        !["lab", "scan", "medicine", "advice"].contains(&i.kind.as_str())
            || i.name.is_empty()
            || i.name.chars().count() > 200
            || [i.morning, i.noon, i.night].iter().any(|n| !(0..=20).contains(n))
            || !(0..=365).contains(&i.days)
    };
    if items.is_empty() || items.len() > 40 || items.iter().any(bad) {
        return Err(StoreError::Invalid("An order set has 1 to 40 lines, each with a name".into()));
    }
    let mut tx = db.begin().await?;
    put(&mut tx, "order_sets", "items", id, &s.name, s.speciality.as_deref(), &text(&items), s.is_active).await?;
    tx.commit().await?;
    order_sets(db, true).await
}

pub async fn save_form(db: &Db, id: Option<&str>, f: &Form) -> Result<Vec<Form>> {
    let mut fields = f.fields.clone();
    for x in &mut fields {
        x.label = x.label.trim().to_owned();
        x.options = x.options.iter().map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()).collect();
    }
    if fields.is_empty() || fields.len() > 40 {
        return Err(StoreError::Invalid("A form has 1 to 40 questions".into()));
    }
    for (i, x) in fields.iter().enumerate() {
        if x.label.is_empty() || x.label.chars().count() > 80 || !["text", "number", "yes_no", "choice"].contains(&x.kind.as_str()) {
            return Err(StoreError::Invalid("Each question needs its words and the kind of answer".into()));
        }
        if x.kind == "choice" && x.options.len() < 2 {
            return Err(StoreError::Invalid(format!("{}: write at least two choices", x.label)));
        }
        if fields[..i].iter().any(|y| y.label.eq_ignore_ascii_case(&x.label)) {
            return Err(StoreError::Invalid(format!("{} is asked twice", x.label)));
        }
    }
    let mut tx = db.begin().await?;
    put(&mut tx, "form_templates", "fields", id, &f.name, f.speciality.as_deref(), &text(&fields), f.is_active).await?;
    tx.commit().await?;
    forms(db, true).await
}

// ---------------------------------------------------------------- the filled form

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Filled {
    pub form_id: String,
    /// Answers in the order of the form's questions; empty: not answered.
    pub answers: Vec<String>,
}

/// What is kept in the note: the form's name and each question with its answer. A number that is not one, or a choice
/// that is not in the list, is refused.
pub(crate) async fn fill(tx: &mut Tx, f: &Filled) -> Result<Option<String>> {
    let row: Option<(String, String)> = sqlx::query_as(&tx.sql("SELECT name, fields FROM form_templates WHERE id = ? AND deleted_at IS NULL"))
        .bind(&f.form_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let (name, fields) = row.ok_or_else(|| StoreError::Invalid("Choose the form again".into()))?;
    let fields: Vec<Field> = serde_json::from_str(&fields).unwrap_or_default();
    let mut out: Vec<Value> = Vec::new();
    for (i, x) in fields.iter().enumerate() {
        let a: String = f.answers.get(i).map(|a| a.trim().chars().take(1000).collect()).unwrap_or_default();
        let ok = a.is_empty()
            || match x.kind.as_str() {
                "number" => a.parse::<f64>().is_ok_and(f64::is_finite),
                "yes_no" => a == "Yes" || a == "No",
                "choice" => x.options.contains(&a),
                _ => true,
            };
        if !ok {
            return Err(StoreError::Invalid(if x.kind == "number" {
                format!("{}: type a number", x.label)
            } else {
                format!("{}: choose from the list", x.label)
            }));
        }
        out.push(json!({"label": x.label, "unit": x.unit, "answer": a}));
    }
    if out.iter().all(|a| a["answer"] == "") {
        return Ok(None);
    }
    Ok(Some(json!({"form_id": f.form_id, "name": name, "answers": out}).to_string()))
}

// ---------------------------------------------------------------- what a new company starts with

/// Today's starter sets and forms, once. The ids are fixed, so a clinic PC and the cloud make the same rows.
pub async fn provision(db: &Db) -> Result<()> {
    const DONE: &str = "doctor.templates_made";
    let done: i64 = sqlx::query_scalar(&db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
        .bind(DONE)
        .fetch_one(db.pool())
        .await?;
    if done > 0 {
        return Ok(());
    }
    let mut tx = db.begin().await?;
    if tx.setting(DONE).await?.is_some() {
        return Ok(());
    }
    let any = |kind: &str, name: &str| Item { kind: kind.into(), name: name.into(), ..Default::default() };
    let paracetamol = Item { morning: 1, noon: 1, night: 1, days: 3, instructions: "After food".into(), ..any("medicine", "Paracetamol 650 mg") };
    let sets = [
        (
            "Diabetes follow-up",
            vec![
                any("lab", "HbA1c"),
                any("lab", "Fasting blood glucose"),
                any("lab", "Serum creatinine"),
                any("advice", "Review current diabetes medicines and diet"),
            ],
        ),
        ("Fever work-up", vec![any("lab", "Complete blood count"), any("lab", "Dengue NS1 antigen"), any("lab", "Malaria antigen"), paracetamol]),
        ("Hypertension review", vec![any("lab", "Lipid profile"), any("lab", "Serum creatinine"), any("scan", "ECG")]),
    ];
    let q = |label: &str, kind: &str, unit: &str, options: &[&str]| Field {
        label: label.into(),
        kind: kind.into(),
        unit: unit.into(),
        options: options.iter().map(|o| (*o).to_owned()).collect(),
    };
    let forms = [
        (
            "Children: growth and development",
            "Pediatrics",
            vec![
                q("Head circumference", "number", "cm", &[]),
                q("Vaccinations up to date", "yes_no", "", &[]),
                q("Feeding", "choice", "", &["Breast", "Formula", "Mixed", "Solid foods"]),
                q("Milestones", "text", "", &[]),
            ],
        ),
        (
            "Dental: examination",
            "Dental",
            vec![q("Teeth involved (FDI numbers)", "text", "", &[]), q("Oral hygiene", "choice", "", &["Good", "Fair", "Poor"]), q("Gums", "text", "", &[])],
        ),
        (
            "Heart: review",
            "Cardiology",
            vec![q("NYHA class", "choice", "", &["I", "II", "III", "IV"]), q("Chest pain", "yes_no", "", &[]), q("ECG findings", "text", "", &[])],
        ),
    ];
    let now = now_ms();
    for (i, (name, items)) in sets.iter().enumerate() {
        let id = format!("01900000-0000-7000-8000-0000000005{:02}", i + 1);
        let items = text(items);
        let cols = [
            ("name", V::T(Some(name))),
            ("speciality", V::T(Some("General Medicine"))),
            ("items", V::T(Some(&items))),
            ("is_active", V::N(Some(1))),
            ("created_at", V::N(Some(now))),
        ];
        make(&mut tx, "order_sets", &id, &cols).await?;
    }
    for (i, (name, speciality, fields)) in forms.iter().enumerate() {
        let id = format!("01900000-0000-7000-8000-0000000006{:02}", i + 1);
        let fields = text(fields);
        let cols = [
            ("name", V::T(Some(name))),
            ("speciality", V::T(Some(speciality))),
            ("fields", V::T(Some(&fields))),
            ("is_active", V::N(Some(1))),
            ("created_at", V::N(Some(now))),
        ];
        make(&mut tx, "form_templates", &id, &cols).await?;
    }
    tx.set_setting(DONE, "1").await?;
    tx.commit().await
}

/// Not when it already arrived from the other side.
async fn make(tx: &mut Tx, table: &str, id: &str, cols: &[(&str, V<'_>)]) -> Result<()> {
    let have: i64 = sqlx::query_scalar(&tx.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {table} WHERE id = ?"))).bind(id).fetch_one(&mut *tx.tx).await?;
    if have == 0 { insert(tx, table, id, cols).await } else { Ok(()) }
}
