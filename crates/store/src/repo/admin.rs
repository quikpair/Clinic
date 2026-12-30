//! Settings for admins (mock-up docs/mockups/admin-setup.html): organisation, clinics with their departments and
//! rooms, staff and their roles, and the company's changes to role permissions. Fields follow today's ClinicFlow.
//!
//! Company admins (and clinic admins for every clinic) may change everything; a clinic admin only their clinics,
//! their staff, and roles below admin. [`Scope`] carries that.

use super::auth::{self, hash_password};
use super::setup::valid_code;
use crate::{Db, Result, StoreError, Tx, now_ms};
use clinicflow_domain::roles::{Permission, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- who may change what

/// What an admin may change: everything, or only some clinics.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub all: bool,
    pub clinics: Vec<String>,
    pub company_admin: bool,
}

impl Scope {
    pub fn clinic(&self, id: &str) -> bool {
        self.all || self.clinics.iter().any(|c| c == id)
    }
    fn check_clinic(&self, id: &str) -> Result<()> {
        if self.clinic(id) { Ok(()) } else { Err(StoreError::Invalid("You can only change your own clinics".into())) }
    }
}

/// The admin scope of a user (none if they are not an admin).
pub async fn scope(db: &Db, user_id: &str) -> Result<Scope> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(&db.sql(
        "SELECT r.key, ur.clinic_id FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ? AND ur.deleted_at IS NULL AND r.key IN ('company_admin', 'clinic_admin')",
    ))
    .bind(user_id)
    .fetch_all(db.pool())
    .await?;
    let mut s = Scope::default();
    for (key, clinic) in rows {
        s.company_admin |= key == "company_admin";
        match clinic {
            None => s.all = true,
            Some(c) if !s.clinics.contains(&c) => s.clinics.push(c),
            Some(_) => {}
        }
    }
    s.all |= s.company_admin;
    Ok(s)
}

fn stamp(tx: &Tx) -> (i64, String) {
    (tx.hlc(), tx.device())
}

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

fn required(s: &str, what: &str) -> Result<String> {
    let t = s.trim();
    if t.is_empty() { Err(StoreError::Invalid(format!("Fill in {what}"))) } else { Ok(t.to_owned()) }
}

// ---------------------------------------------------------------- organisation

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Organisation {
    pub name: String,
    #[serde(default)]
    pub legal_name: Option<String>,
    pub code: String,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    #[serde(default)]
    pub gstin: Option<String>,
    #[serde(default)]
    pub pan: Option<String>,
    /// Public bookings ask for a one-time code first.
    #[serde(default)]
    pub booking_otp: bool,
    /// The code starts every MRN: it cannot change once patients exist.
    #[serde(default)]
    pub code_locked: bool,
}

/// Text settings `organization.<key>` held on this screen (besides name and code).
const ORG_TEXT: [&str; 10] = ["legal_name", "timezone", "phone", "email", "address", "city", "state", "postal_code", "gstin", "pan"];

async fn settings(db: &Db) -> Result<BTreeMap<String, String>> {
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT key, value FROM organization_settings WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
    Ok(rows.into_iter().map(|(k, v)| (k, v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v)).unwrap_or_default())).collect())
}

async fn patients_exist(db: &Db) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM patients").fetch_one(db.pool()).await? > 0)
}

pub async fn organisation(db: &Db) -> Result<Organisation> {
    let s = settings(db).await?;
    let get = |k: &str| s.get(&format!("organization.{k}")).cloned().filter(|v| !v.is_empty());
    Ok(Organisation {
        name: get("name").unwrap_or_default(),
        legal_name: get("legal_name"),
        code: get("code").unwrap_or_default(),
        timezone: get("timezone").or(Some("Asia/Kolkata".into())),
        phone: get("phone"),
        email: get("email"),
        address: get("address"),
        city: get("city"),
        state: get("state"),
        postal_code: get("postal_code"),
        gstin: get("gstin"),
        pan: get("pan"),
        booking_otp: s.get("booking.public_otp").is_some_and(|v| v == "1"),
        code_locked: patients_exist(db).await?,
    })
}

pub async fn save_organisation(db: &Db, o: &Organisation) -> Result<Organisation> {
    let name = required(&o.name, "the company name")?;
    let code = o.code.trim().to_uppercase();
    if !valid_code(&code) {
        return Err(StoreError::Invalid("Company code: 2–6 capital letters or digits (e.g. ASC)".into()));
    }
    let now = organisation(db).await?;
    if code != now.code && now.code_locked {
        return Err(StoreError::Conflict("The company code starts every patient number, so it cannot change once patients exist".into()));
    }
    if let Some(e) = clean(&o.email)
        && !e.contains('@')
    {
        return Err(StoreError::Invalid("Email is not valid".into()));
    }
    let mut tx = db.begin().await?;
    tx.set_setting("organization.name", &name).await?;
    tx.set_setting("organization.code", &code).await?;
    let vals = [&o.legal_name, &o.timezone, &o.phone, &o.email, &o.address, &o.city, &o.state, &o.postal_code, &o.gstin, &o.pan];
    for (k, v) in ORG_TEXT.iter().zip(vals) {
        let v = clean(v).unwrap_or_default();
        let v = if *k == "gstin" || *k == "pan" { v.to_uppercase() } else { v };
        tx.set_setting(&format!("organization.{k}"), &v).await?;
    }
    tx.set_setting("booking.public_otp", if o.booking_otp { "1" } else { "0" }).await?;
    tx.commit().await?;
    organisation(db).await
}

// ---------------------------------------------------------------- clinics

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Clinic {
    #[serde(default)]
    pub id: String,
    pub code: String,
    pub name: String,
    /// The address is kept as JSON like today's app: line1, city, state, postal_code.
    #[serde(default)]
    pub line1: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    #[serde(default)]
    pub map_url: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    /// open | closed (stored as active / inactive like today).
    #[serde(default)]
    pub open: bool,
    /// `booked`: by booked token number; `arrival`: in the order patients reach.
    #[serde(default)]
    pub call_order: String,
    /// Online booking for today closes at `HH:MM` (none: until the last free time).
    #[serde(default)]
    pub same_day_until: Option<String>,
    #[serde(default)]
    pub departments: i64,
    #[serde(default)]
    pub rooms: i64,
    /// The code is in bill numbers: it cannot change once bills exist.
    #[serde(default)]
    pub code_locked: bool,
}

#[derive(sqlx::FromRow)]
struct ClinicRow {
    id: String,
    code: String,
    name: String,
    address: Option<String>,
    map_url: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    timezone: String,
    token_settings: Option<String>,
    booking_settings: Option<String>,
    status: String,
}

fn json_of(s: &Option<String>) -> Value {
    s.as_deref().and_then(|s| serde_json::from_str(s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

async fn clinic_from(db: &Db, r: ClinicRow) -> Result<Clinic> {
    let count = |t: &'static str| {
        let id = r.id.clone();
        async move {
            sqlx::query_scalar::<_, i64>(&db.sql(&format!("SELECT COUNT(*) FROM {t} WHERE clinic_id = ? AND deleted_at IS NULL")))
                .bind(id)
                .fetch_one(db.pool())
                .await
        }
    };
    let (departments, rooms, bills) = (count("departments").await?, count("rooms").await?, count("invoices").await?);
    let token = json_of(&r.token_settings);
    let booking = json_of(&r.booking_settings);
    // An older plain-text address counts as the first line.
    let addr = match &r.address {
        Some(a) if !a.trim_start().starts_with('{') => json!({"line1": a}),
        a => json_of(a),
    };
    let part = |k: &str| addr[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    Ok(Clinic {
        line1: part("line1"),
        city: part("city"),
        state: part("state"),
        postal_code: part("postal_code"),
        open: r.status == "active",
        call_order: token["call_order"].as_str().unwrap_or("booked").to_owned(),
        same_day_until: booking["same_day_until"].as_str().filter(|s| !s.is_empty()).map(String::from),
        id: r.id,
        code: r.code,
        name: r.name,
        map_url: r.map_url,
        phone: r.phone,
        email: r.email,
        timezone: Some(r.timezone),
        departments,
        rooms,
        code_locked: bills > 0,
    })
}

const CLINIC_COLS: &str = "id, code, name, address, map_url, phone, email, timezone, token_settings, booking_settings, status";

pub async fn clinics(db: &Db, scope: &Scope) -> Result<Vec<Clinic>> {
    let rows: Vec<ClinicRow> =
        sqlx::query_as(&format!("SELECT {CLINIC_COLS} FROM clinics WHERE deleted_at IS NULL ORDER BY name")).fetch_all(db.pool()).await?;
    let mut out = Vec::new();
    for r in rows.into_iter().filter(|r| scope.clinic(&r.id)) {
        out.push(clinic_from(db, r).await?);
    }
    Ok(out)
}

pub async fn clinic(db: &Db, id: &str) -> Result<Clinic> {
    let r: ClinicRow = sqlx::query_as(&db.sql(&format!("SELECT {CLINIC_COLS} FROM clinics WHERE id = ? AND deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    clinic_from(db, r).await
}

/// The address JSON with this form's parts (other keys kept); `None` when it is all empty.
fn address_of(now: &Value, c: &Clinic) -> Option<String> {
    let mut a = now.clone();
    for (k, v) in [("line1", &c.line1), ("city", &c.city), ("state", &c.state), ("postal_code", &c.postal_code)] {
        a[k] = json!(clean(v));
    }
    let empty = a.as_object().is_none_or(|o| o.values().all(|v| v.is_null() || v.as_str() == Some("")));
    (!empty).then(|| a.to_string())
}

fn valid_time(t: &str) -> bool {
    let Some((h, m)) = t.split_once(':') else { return false };
    h.len() == 2 && m.len() == 2 && h.parse::<u8>().is_ok_and(|h| h < 24) && m.parse::<u8>().is_ok_and(|m| m < 60)
}

/// Create (empty id) or change a clinic. Only company admins (or clinic admins for all clinics) add clinics.
pub async fn save_clinic(db: &Db, scope: &Scope, c: &Clinic) -> Result<Clinic> {
    let name = required(&c.name, "the clinic name")?;
    let code = c.code.trim().to_uppercase();
    if !valid_code(&code) {
        return Err(StoreError::Invalid("Clinic code: 2–6 capital letters or digits (e.g. PMN)".into()));
    }
    let call_order = if c.call_order == "arrival" { "arrival" } else { "booked" };
    let until = clean(&c.same_day_until);
    if until.as_deref().is_some_and(|t| !valid_time(t)) {
        return Err(StoreError::Invalid("Online booking closes at: a time like 16:00".into()));
    }
    let status = if c.open { "active" } else { "inactive" };
    let mut tx = db.begin().await?;
    let id = if c.id.is_empty() {
        if !scope.all {
            return Err(StoreError::Invalid("Only a company admin can add a clinic".into()));
        }
        let id = clinicflow_domain::new_id();
        let token = json!({"pad": 2, "call_order": call_order});
        let booking = json!({"same_day_until": until});
        let address = address_of(&json!({}), c);
        super::demo::put(
            &mut tx,
            "clinics",
            "id, code, name, address, map_url, phone, email, timezone, token_settings, booking_settings, status, created_at",
            vec![
                json!(id),
                json!(code),
                json!(name),
                json!(address),
                json!(clean(&c.map_url)),
                json!(clean(&c.phone)),
                json!(clean(&c.email)),
                json!(clean(&c.timezone).unwrap_or_else(|| "Asia/Kolkata".into())),
                json!(token.to_string()),
                json!(booking.to_string()),
                json!(status),
                json!(now_ms()),
            ],
        )
        .await
        .map_err(|e| if e.is_unique_violation() { StoreError::Conflict(format!("Another clinic already uses the code {code}")) } else { e })?;
        id
    } else {
        scope.check_clinic(&c.id)?;
        let now = clinic(db, &c.id).await?;
        if code != now.code && now.code_locked {
            return Err(StoreError::Conflict("The clinic code is in bill numbers, so it cannot change once bills exist".into()));
        }
        let (token, booking, addr): (Option<String>, Option<String>, Option<String>) =
            sqlx::query_as(&tx.sql("SELECT token_settings, booking_settings, address FROM clinics WHERE id = ?")).bind(&c.id).fetch_one(&mut *tx.tx).await?;
        let (mut token, mut booking) = (json_of(&token), json_of(&booking));
        let address = address_of(&json_of(&addr), c);
        token["call_order"] = json!(call_order);
        booking["same_day_until"] = json!(until);
        let (hlc, dev) = stamp(&tx);
        let q = tx.sql(
            "UPDATE clinics SET code = ?, name = ?, address = ?, map_url = ?, phone = ?, email = ?, timezone = ?, token_settings = ?, booking_settings = ?, status = ?, \
             version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
        );
        sqlx::query(&q)
            .bind(&code)
            .bind(&name)
            .bind(address)
            .bind(clean(&c.map_url))
            .bind(clean(&c.phone))
            .bind(clean(&c.email))
            .bind(clean(&c.timezone).unwrap_or_else(|| "Asia/Kolkata".into()))
            .bind(token.to_string())
            .bind(booking.to_string())
            .bind(status)
            .bind(hlc)
            .bind(dev)
            .bind(&c.id)
            .execute(&mut *tx.tx)
            .await
            .map_err(|e| {
                let e = StoreError::from(e);
                if e.is_unique_violation() { StoreError::Conflict(format!("Another clinic already uses the code {code}")) } else { e }
            })?;
        tx.log("clinics", &c.id, "update", &json!({"name": name, "code": code})).await?;
        c.id.clone()
    };
    tx.commit().await?;
    clinic(db, &id).await
}

// ---------------------------------------------------------------- departments and rooms

#[derive(Clone, Debug, Default, Serialize, Deserialize, sqlx::FromRow)]
pub struct Department {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub clinic_id: String,
    pub code: String,
    pub name: String,
    /// active | inactive
    #[serde(default)]
    pub status: String,
}

pub async fn departments(db: &Db, clinic_id: &str) -> Result<Vec<Department>> {
    Ok(sqlx::query_as(&db.sql("SELECT id, clinic_id, code, name, status FROM departments WHERE clinic_id = ? AND deleted_at IS NULL ORDER BY name"))
        .bind(clinic_id)
        .fetch_all(db.pool())
        .await?)
}

pub async fn save_department(db: &Db, scope: &Scope, d: &Department) -> Result<Department> {
    scope.check_clinic(&d.clinic_id)?;
    clinic(db, &d.clinic_id).await?;
    let name = required(&d.name, "the department name")?;
    let code = d.code.trim().to_uppercase();
    if code.is_empty() || code.len() > 16 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(StoreError::Invalid("Department code: up to 16 letters or digits (e.g. GEN)".into()));
    }
    let status = if d.status == "inactive" { "inactive" } else { "active" };
    let taken = |e: StoreError| if e.is_unique_violation() { StoreError::Conflict(format!("This clinic already has a department {code}")) } else { e };
    let mut tx = db.begin().await?;
    let id = if d.id.is_empty() {
        let id = clinicflow_domain::new_id();
        super::demo::put(
            &mut tx,
            "departments",
            "id, clinic_id, code, name, status",
            vec![json!(id), json!(d.clinic_id), json!(code), json!(name), json!(status)],
        )
        .await
        .map_err(taken)?;
        id
    } else {
        let (hlc, dev) = stamp(&tx);
        let q = tx.sql("UPDATE departments SET code = ?, name = ?, status = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND clinic_id = ?");
        let n = sqlx::query(&q)
            .bind(&code)
            .bind(&name)
            .bind(status)
            .bind(hlc)
            .bind(dev)
            .bind(&d.id)
            .bind(&d.clinic_id)
            .execute(&mut *tx.tx)
            .await
            .map_err(|e| taken(e.into()))?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        tx.log("departments", &d.id, "update", &json!({"name": name})).await?;
        d.id.clone()
    };
    tx.commit().await?;
    Ok(Department { id, clinic_id: d.clinic_id.clone(), code, name, status: status.into() })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, sqlx::FromRow)]
pub struct Room {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub clinic_id: String,
    #[serde(default)]
    pub department_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub floor: Option<String>,
    #[serde(default)]
    pub status: String,
}

pub async fn rooms(db: &Db, clinic_id: &str) -> Result<Vec<Room>> {
    Ok(sqlx::query_as(&db.sql("SELECT id, clinic_id, department_id, name, floor, status FROM rooms WHERE clinic_id = ? AND deleted_at IS NULL ORDER BY name"))
        .bind(clinic_id)
        .fetch_all(db.pool())
        .await?)
}

pub async fn save_room(db: &Db, scope: &Scope, r: &Room) -> Result<Room> {
    scope.check_clinic(&r.clinic_id)?;
    clinic(db, &r.clinic_id).await?;
    let name = required(&r.name, "the room name")?;
    let dept = clean(&r.department_id);
    if let Some(d) = &dept
        && !departments(db, &r.clinic_id).await?.iter().any(|x| &x.id == d)
    {
        return Err(StoreError::Invalid("That department is not in this clinic".into()));
    }
    let status = if r.status == "inactive" { "inactive" } else { "active" };
    let floor = clean(&r.floor);
    let mut tx = db.begin().await?;
    let id = if r.id.is_empty() {
        let id = clinicflow_domain::new_id();
        super::demo::put(
            &mut tx,
            "rooms",
            "id, clinic_id, department_id, name, floor, status",
            vec![json!(id), json!(r.clinic_id), json!(dept), json!(name), json!(floor), json!(status)],
        )
        .await?;
        id
    } else {
        let (hlc, dev) = stamp(&tx);
        let q = tx.sql(
            "UPDATE rooms SET department_id = ?, name = ?, floor = ?, status = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND clinic_id = ?",
        );
        let n =
            sqlx::query(&q).bind(&dept).bind(&name).bind(&floor).bind(status).bind(hlc).bind(dev).bind(&r.id).bind(&r.clinic_id).execute(&mut *tx.tx).await?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        tx.log("rooms", &r.id, "update", &json!({"name": name})).await?;
        r.id.clone()
    };
    tx.commit().await?;
    Ok(Room { id, clinic_id: r.clinic_id.clone(), department_id: dept, name, floor, status: status.into() })
}

// ---------------------------------------------------------------- staff

/// One role a person holds, at one clinic or (no clinic) everywhere.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub role: String,
    #[serde(default)]
    pub clinic_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Staff {
    pub id: String,
    pub name: String,
    pub email: String,
    pub phone: Option<String>,
    /// active | disabled
    pub status: String,
    pub last_login_at: Option<i64>,
    pub roles: Vec<Grant>,
    pub default_clinic: Option<String>,
    /// Off: on the staff list for attendance and salary only; not counted in the plan's staff.
    pub can_sign_in: bool,
}

/// Someone who never signs in has no email; the column wants one of its own for each person.
const NO_EMAIL: &str = "none:";

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StaffInput {
    pub name: String,
    pub email: String,
    #[serde(default)]
    pub phone: Option<String>,
    /// Required for someone new; ignored when changing someone.
    #[serde(default)]
    pub password: Option<String>,
    pub roles: Vec<Grant>,
    #[serde(default)]
    pub default_clinic: Option<String>,
    /// On the staff list only: no email and no password.
    #[serde(default)]
    pub never_signs_in: bool,
}

pub async fn staff(db: &Db, scope: &Scope) -> Result<Vec<Staff>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: String,
        name: String,
        email: String,
        phone: Option<String>,
        status: String,
        last_login_at: Option<i64>,
        can_sign_in: i64,
    }
    let users: Vec<Row> = sqlx::query_as("SELECT id, name, email, phone, status, last_login_at, can_sign_in FROM users WHERE deleted_at IS NULL ORDER BY name")
        .fetch_all(db.pool())
        .await?;
    let grants: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT ur.user_id, r.key, ur.clinic_id FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.deleted_at IS NULL ORDER BY ur.updated_at",
    )
    .fetch_all(db.pool())
    .await?;
    let defaults: Vec<(String, String)> =
        sqlx::query_as("SELECT user_id, clinic_id FROM user_clinics WHERE deleted_at IS NULL AND is_default = 1").fetch_all(db.pool()).await?;
    let mut out = Vec::new();
    for u in users {
        let roles: Vec<Grant> = grants.iter().filter(|(id, ..)| *id == u.id).map(|(_, r, c)| Grant { role: r.clone(), clinic_id: c.clone() }).collect();
        // A clinic admin sees the people who work in their clinics.
        let visible = scope.all || roles.iter().any(|g| g.clinic_id.as_deref().is_some_and(|c| scope.clinic(c)));
        if !visible {
            continue;
        }
        let default_clinic = defaults.iter().find(|(id, _)| *id == u.id).map(|(_, c)| c.clone());
        let email = if u.email.starts_with(NO_EMAIL) { String::new() } else { u.email };
        let can_sign_in = u.can_sign_in == 1;
        out.push(Staff { id: u.id, name: u.name, email, phone: u.phone, status: u.status, last_login_at: u.last_login_at, roles, default_clinic, can_sign_in });
    }
    Ok(out)
}

pub async fn staff_one(db: &Db, scope: &Scope, id: &str) -> Result<Staff> {
    staff(db, scope).await?.into_iter().find(|s| s.id == id).ok_or(StoreError::NotFound)
}

/// Check the roles an admin wants to give: real roles, clinics they may change, admin roles only by company admins.
fn check_grants(scope: &Scope, grants: &[Grant], clinic_ids: &[String]) -> Result<Vec<(Role, Option<String>)>> {
    let mut out: Vec<(Role, Option<String>)> = Vec::new();
    for g in grants {
        let role = Role::parse(&g.role).ok_or_else(|| StoreError::Invalid(format!("Unknown role {}", g.role)))?;
        let clinic = clean(&g.clinic_id);
        if let Some(c) = &clinic {
            if !clinic_ids.contains(c) {
                return Err(StoreError::Invalid("Unknown clinic".into()));
            }
            scope.check_clinic(c)?;
        } else if !scope.all {
            return Err(StoreError::Invalid("Only a company admin can give a role for all clinics".into()));
        }
        if role == Role::CompanyAdmin && !scope.company_admin {
            return Err(StoreError::Invalid("Only a company admin can make another company admin".into()));
        }
        let clinic = if role == Role::CompanyAdmin { None } else { clinic };
        if !out.iter().any(|(r, c)| *r == role && *c == clinic) {
            out.push((role, clinic));
        }
    }
    if out.is_empty() {
        return Err(StoreError::Invalid("Give at least one role — without one this person can't do anything".into()));
    }
    Ok(out)
}

async fn company_admins(tx: &mut Tx) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(&tx.sql(
        "SELECT DISTINCT u.id FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE r.key = 'company_admin' AND u.status = 'active' AND u.deleted_at IS NULL AND ur.deleted_at IS NULL",
    ))
    .fetch_all(&mut *tx.tx)
    .await?)
}

/// Add someone (with a first password) or change their name, phone, roles and the clinic the app opens in.
/// `actor` is the admin doing it: they cannot take admin away from themselves.
pub async fn save_staff(db: &Db, scope: &Scope, actor: &str, id: Option<&str>, s: &StaffInput) -> Result<Staff> {
    let name = required(&s.name, "the name")?;
    let mut email = s.email.trim().to_lowercase();
    if !s.never_signs_in && (!email.contains('@') || email.contains(' ')) {
        return Err(StoreError::Invalid("Email is not valid".into()));
    }
    let before = match id {
        Some(uid) => Some(staff_one(db, scope, uid).await?),
        None => None,
    };
    // Turned on for someone who could not: they need a password of their own.
    let starts = !s.never_signs_in && before.as_ref().is_some_and(|b| !b.can_sign_in);
    let password = s.password.clone().unwrap_or_default();
    if starts && password.chars().count() < 8 {
        return Err(StoreError::Invalid("Give them a first password of at least 8 characters".into()));
    }
    if s.never_signs_in {
        if id == Some(actor) {
            return Err(StoreError::Invalid("You can't turn off your own sign-in".into()));
        }
        // An address they had is kept, for when they sign in again.
        email = before.as_ref().map(|b| b.email.clone()).filter(|e| !e.is_empty()).unwrap_or_else(|| format!("{NO_EMAIL}{}", clinicflow_domain::new_id()));
    }
    let clinic_ids: Vec<String> = sqlx::query_scalar("SELECT id FROM clinics WHERE deleted_at IS NULL").fetch_all(db.pool()).await?;
    let grants = check_grants(scope, &s.roles, &clinic_ids)?;
    if s.never_signs_in && grants.iter().any(|(r, _)| r.is_admin()) {
        return Err(StoreError::Invalid("An admin has to sign in. Choose another role".into()));
    }
    let phone = clean(&s.phone);
    let mut tx = db.begin().await?;
    let had_admin = !company_admins(&mut tx).await?.is_empty();
    let user_id = match id {
        None => {
            // Nobody knows this one, and it is never asked for.
            let password = if !s.never_signs_in { password.clone() } else { auth::new_token() };
            let (first_role, first_clinic) = grants[0].clone();
            // The first role at its own clinic, so nothing wider than asked for is ever given.
            auth::create_user(&mut tx, &email, &name, first_role, &password, first_clinic.as_deref())
                .await
                .map_err(|e| if e.is_unique_violation() { StoreError::Conflict(format!("{email} is already used by someone")) } else { e })?
        }
        Some(uid) => {
            let (hlc, dev) = stamp(&tx);
            let q = tx.sql("UPDATE users SET name = ?, email = ?, phone = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
            sqlx::query(&q).bind(&name).bind(&email).bind(&phone).bind(hlc).bind(dev).bind(uid).execute(&mut *tx.tx).await.map_err(|e| {
                let e = StoreError::from(e);
                if e.is_unique_violation() { StoreError::Conflict(format!("{email} is already used by someone")) } else { e }
            })?;
            tx.log("users", uid, "update", &json!({"name": name})).await?;
            uid.to_owned()
        }
    };
    if phone.is_some() && id.is_none() {
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql("UPDATE users SET phone = ?, updated_at = ?, updated_by_device = ? WHERE id = ?"))
            .bind(&phone)
            .bind(hlc)
            .bind(dev)
            .bind(&user_id)
            .execute(&mut *tx.tx)
            .await?;
    }
    if before.as_ref().is_none_or(|b| b.can_sign_in) == s.never_signs_in {
        let (hlc, dev) = stamp(&tx);
        sqlx::query(&tx.sql("UPDATE users SET can_sign_in = ?, updated_at = ?, updated_by_device = ? WHERE id = ?"))
            .bind(i64::from(!s.never_signs_in))
            .bind(hlc)
            .bind(dev)
            .bind(&user_id)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("users", &user_id, "update", &json!({"can_sign_in": !s.never_signs_in})).await?;
        if s.never_signs_in {
            sqlx::query(&tx.sql("DELETE FROM sessions WHERE user_id = ?")).bind(&user_id).execute(&mut *tx.tx).await?;
        }
    }
    if starts {
        let (hlc, dev) = stamp(&tx);
        let hash = hash_password(&password)?;
        sqlx::query(&tx.sql("UPDATE users SET password_hash = ?, updated_at = ?, updated_by_device = ? WHERE id = ?"))
            .bind(hash)
            .bind(hlc)
            .bind(dev)
            .bind(&user_id)
            .execute(&mut *tx.tx)
            .await?;
    }
    set_grants(&mut tx, scope, &user_id, &grants).await?;
    if user_id == actor {
        let still_admin = grants.iter().any(|(r, _)| r.is_admin());
        if !still_admin {
            return Err(StoreError::Invalid("You can't take admin away from yourself".into()));
        }
    }
    if had_admin && company_admins(&mut tx).await?.is_empty() {
        return Err(StoreError::Invalid("The company needs at least one company admin".into()));
    }
    // The clinics this person works in, and the one the app opens in.
    let mut clinics: Vec<String> = grants.iter().filter_map(|(_, c)| c.clone()).collect();
    if let Some(d) = clean(&s.default_clinic) {
        if !clinic_ids.contains(&d) {
            return Err(StoreError::Invalid("Unknown clinic".into()));
        }
        clinics.retain(|c| *c != d);
        clinics.insert(0, d);
    }
    clinics.dedup();
    set_clinics(&mut tx, &user_id, &clinics).await?;
    tx.commit().await?;
    staff_one(db, &Scope { all: true, ..Default::default() }, &user_id).await
}

/// Make the user's roles exactly `grants`, within what this admin may change (roles at other clinics stay).
async fn set_grants(tx: &mut Tx, scope: &Scope, user_id: &str, grants: &[(Role, Option<String>)]) -> Result<()> {
    let held: Vec<(String, String, Option<String>)> = sqlx::query_as(
        &tx.sql("SELECT ur.id, r.key, ur.clinic_id FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ? AND ur.deleted_at IS NULL"),
    )
    .bind(user_id)
    .fetch_all(&mut *tx.tx)
    .await?;
    for (rid, key, clinic) in held {
        let in_scope = match &clinic {
            Some(c) => scope.clinic(c),
            None => scope.all,
        };
        let keep = grants.iter().any(|(r, c)| r.as_str() == key && *c == clinic);
        if in_scope && !keep {
            if key == "company_admin" && !scope.company_admin {
                continue;
            }
            let (hlc, dev) = stamp(tx);
            sqlx::query(&tx.sql("UPDATE user_roles SET deleted_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
                .bind(now_ms())
                .bind(hlc)
                .bind(dev)
                .bind(&rid)
                .execute(&mut *tx.tx)
                .await?;
            tx.log("user_roles", &rid, "delete", &json!({"user_id": user_id, "role": key})).await?;
        }
    }
    for (role, clinic) in grants {
        let role_id = auth::ensure_role(tx, *role).await?;
        let (hlc, dev) = stamp(tx);
        let q = tx.sql(
            "INSERT INTO user_roles (id, user_id, role_id, clinic_id, clinic_key, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 1, ?, ?) \
             ON CONFLICT (user_id, role_id, clinic_key) DO UPDATE SET deleted_at = NULL, version = user_roles.version + 1, updated_at = excluded.updated_at, updated_by_device = excluded.updated_by_device \
             WHERE user_roles.deleted_at IS NOT NULL",
        );
        let id = clinicflow_domain::new_id();
        sqlx::query(&q)
            .bind(&id)
            .bind(user_id)
            .bind(&role_id)
            .bind(clinic.as_deref())
            .bind(clinic.as_deref().unwrap_or(""))
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("user_roles", &id, "upsert", &json!({"user_id": user_id, "role": role.as_str(), "clinic_id": clinic})).await?;
    }
    Ok(())
}

/// `clinics[0]` is where the app opens.
async fn set_clinics(tx: &mut Tx, user_id: &str, clinics: &[String]) -> Result<()> {
    let (hlc, dev) = stamp(tx);
    sqlx::query(
        &tx.sql("UPDATE user_clinics SET is_default = 0, version = version + 1, updated_at = ?, updated_by_device = ? WHERE user_id = ? AND is_default = 1"),
    )
    .bind(hlc)
    .bind(&dev)
    .bind(user_id)
    .execute(&mut *tx.tx)
    .await?;
    for (i, c) in clinics.iter().enumerate() {
        let (hlc, dev) = stamp(tx);
        let q = tx.sql(
            "INSERT INTO user_clinics (user_id, clinic_id, is_default, version, updated_at, updated_by_device) VALUES (?, ?, ?, 1, ?, ?) \
             ON CONFLICT (user_id, clinic_id) DO UPDATE SET is_default = excluded.is_default, deleted_at = NULL, version = user_clinics.version + 1, \
             updated_at = excluded.updated_at, updated_by_device = excluded.updated_by_device",
        );
        sqlx::query(&q).bind(user_id).bind(c).bind((i == 0) as i64).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
        tx.log("user_clinics", user_id, "upsert", &json!({"clinic_id": c, "is_default": i == 0})).await?;
    }
    Ok(())
}

/// Turn someone's access off (signed out everywhere at once; their history stays) or back on.
pub async fn set_access(db: &Db, scope: &Scope, actor: &str, id: &str, on: bool) -> Result<Staff> {
    staff_one(db, scope, id).await?;
    if id == actor && !on {
        return Err(StoreError::Invalid("You can't turn off your own access".into()));
    }
    let mut tx = db.begin().await?;
    let had_admin = !company_admins(&mut tx).await?.is_empty();
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql("UPDATE users SET status = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(if on { "active" } else { "disabled" })
        .bind(hlc)
        .bind(dev)
        .bind(id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("users", id, "update", &json!({"status": if on { "active" } else { "disabled" }})).await?;
    if !on {
        sqlx::query(&tx.sql("DELETE FROM sessions WHERE user_id = ?")).bind(id).execute(&mut *tx.tx).await?;
        if had_admin && company_admins(&mut tx).await?.is_empty() {
            return Err(StoreError::Invalid("The company needs at least one company admin".into()));
        }
    }
    tx.commit().await?;
    staff_one(db, scope, id).await
}

/// A new password set by an admin; the person is signed out everywhere.
pub async fn reset_password(db: &Db, scope: &Scope, id: &str, password: &str) -> Result<()> {
    if !staff_one(db, scope, id).await?.can_sign_in {
        return Err(StoreError::Invalid("They don't sign in. Turn on Can sign in first".into()));
    }
    if password.chars().count() < 8 {
        return Err(StoreError::Invalid("Password must be at least 8 characters".into()));
    }
    let hash = hash_password(password)?;
    let mut tx = db.begin().await?;
    let (hlc, dev) = stamp(&tx);
    sqlx::query(&tx.sql("UPDATE users SET password_hash = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(hash)
        .bind(hlc)
        .bind(dev)
        .bind(id)
        .execute(&mut *tx.tx)
        .await?;
    tx.log("users", id, "update", &json!({"password": "changed"})).await?;
    sqlx::query(&tx.sql("DELETE FROM sessions WHERE user_id = ?")).bind(id).execute(&mut *tx.tx).await?;
    tx.commit().await
}

// ---------------------------------------------------------------- roles

#[derive(Clone, Debug, Serialize)]
pub struct RoleInfo {
    pub key: String,
    pub label: String,
    /// Company admins: everything, cannot be changed.
    pub fixed: bool,
    pub permissions: Vec<String>,
    pub people: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PermissionInfo {
    pub key: &'static str,
    pub label: &'static str,
    pub group: &'static str,
}

pub fn permission_list() -> Vec<PermissionInfo> {
    Permission::ALL.into_iter().map(|p| PermissionInfo { key: p.as_str(), label: p.label(), group: p.group() }).collect()
}

pub async fn roles(db: &Db) -> Result<Vec<RoleInfo>> {
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT r.key, COUNT(DISTINCT ur.user_id) FROM user_roles ur JOIN roles r ON r.id = ur.role_id JOIN users u ON u.id = ur.user_id \
         WHERE ur.deleted_at IS NULL AND u.deleted_at IS NULL AND u.status = 'active' GROUP BY r.key",
    )
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for r in Role::ALL {
        let perms = clinicflow_domain::roles::effective(r, &auth::role_changes(db, r).await?);
        out.push(RoleInfo {
            key: r.as_str().into(),
            label: r.label().into(),
            fixed: r == Role::CompanyAdmin,
            permissions: perms.into_iter().map(|p| p.as_str().to_owned()).collect(),
            people: counts.iter().find(|(k, _)| k == r.as_str()).map(|(_, n)| *n).unwrap_or(0),
        });
    }
    Ok(out)
}

/// Set a role's permissions. Only company admins change admin roles; nobody gives a permission they don't hold.
pub async fn set_role(db: &Db, scope: &Scope, actor_permissions: &[String], role: &str, permissions: &[String]) -> Result<RoleInfo> {
    let role = Role::parse(role).ok_or(StoreError::NotFound)?;
    if role == Role::CompanyAdmin {
        return Err(StoreError::Invalid("Company admins always have everything".into()));
    }
    if role == Role::ClinicAdmin && !scope.company_admin {
        return Err(StoreError::Invalid("Only a company admin can change what clinic admins may do".into()));
    }
    let wanted: Vec<Permission> =
        permissions.iter().map(|p| Permission::parse(p).ok_or_else(|| StoreError::Invalid(format!("Unknown permission {p}")))).collect::<Result<_>>()?;
    let now = clinicflow_domain::roles::effective(role, &auth::role_changes(db, role).await?);
    for p in Permission::ALL {
        let changes = wanted.contains(&p) != now.contains(&p);
        if changes && !actor_permissions.iter().any(|x| x == p.as_str()) {
            return Err(StoreError::Invalid(format!("You can't change \"{}\": you don't have it yourself", p.label())));
        }
    }
    let mut tx = db.begin().await?;
    for p in Permission::ALL {
        let allowed = wanted.contains(&p);
        let (hlc, dev) = stamp(&tx);
        let q = tx.sql(
            "INSERT INTO role_permissions (id, role_key, permission, allowed, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 1, ?, ?) \
             ON CONFLICT (role_key, permission) DO UPDATE SET allowed = excluded.allowed, deleted_at = NULL, version = role_permissions.version + 1, \
             updated_at = excluded.updated_at, updated_by_device = excluded.updated_by_device",
        );
        let id = clinicflow_domain::new_id();
        sqlx::query(&q).bind(&id).bind(role.as_str()).bind(p.as_str()).bind(allowed as i64).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
        tx.log("role_permissions", &id, "upsert", &json!({"role": role.as_str(), "permission": p.as_str(), "allowed": allowed})).await?;
    }
    tx.commit().await?;
    roles(db).await?.into_iter().find(|r| r.key == role.as_str()).ok_or(StoreError::NotFound)
}

// ---------------------------------------------------------------- plan usage

#[derive(Clone, Debug, Serialize, Default)]
pub struct Usage {
    pub clinics: i64,
    pub staff: i64,
    pub patients: i64,
    pub whatsapp_numbers: i64,
    pub visits_this_month: i64,
    pub doctors: i64,
    pub screens: i64,
    pub bookings_this_month: i64,
}

pub async fn usage(db: &Db) -> Result<Usage> {
    let n = |q: &'static str| async move { sqlx::query_scalar::<_, i64>(q).fetch_one(db.pool()).await };
    let month = &crate::today()[..7];
    let visits: i64 =
        sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM encounters WHERE visit_date LIKE ?")).bind(format!("{month}%")).fetch_one(db.pool()).await?;
    let bookings: i64 = sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM appointments WHERE deleted_at IS NULL AND created_at >= ?"))
        .bind(crate::db::day_ms(&format!("{month}-01")))
        .fetch_one(db.pool())
        .await?;
    Ok(Usage {
        clinics: n("SELECT COUNT(*) FROM clinics WHERE deleted_at IS NULL AND status = 'active'").await?,
        staff: n("SELECT COUNT(*) FROM users WHERE deleted_at IS NULL AND status = 'active' AND can_sign_in = 1").await?,
        patients: n("SELECT COUNT(*) FROM patients WHERE deleted_at IS NULL").await?,
        whatsapp_numbers: n("SELECT COUNT(*) FROM whatsapp_phone_numbers WHERE is_active = 1").await?,
        visits_this_month: visits,
        doctors: n("SELECT COUNT(*) FROM practitioners WHERE deleted_at IS NULL AND status = 'active'").await?,
        screens: n("SELECT COUNT(*) FROM devices WHERE deleted_at IS NULL AND status <> 'revoked'").await?,
        bookings_this_month: bookings,
    })
}
