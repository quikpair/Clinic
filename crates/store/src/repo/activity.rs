//! Settings › Activity (today's audit log, port step 1c): who changed what on this server, newest first.

use crate::{Db, Result, StoreError};
use clinicflow_domain::Paise;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Filter {
    /// `YYYY-MM-DD`
    #[serde(default)]
    pub day: String,
    #[serde(default)]
    pub user_id: String,
    /// A key of [`KINDS`]
    #[serde(default)]
    pub kind: String,
    /// Load more: entries older than this one.
    pub before: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub at: i64,
    /// Hands to `before`.
    pub key: i64,
    /// None: ClinicFlow itself, or the patient.
    pub who: Option<String>,
    pub what: String,
    pub detail: String,
}

/// What the page can be narrowed to: (key, words, tables).
pub const KINDS: [(&str, &str, &[&str]); 7] = [
    (
        "money",
        "Bills and payments",
        &[
            "invoices",
            "payments",
            "refunds",
            "refund_approvals",
            "cash_shifts",
            "expenses",
            "recurring_expenses",
            "payouts",
            "credit_accounts",
            "payment_accounts",
            "account_moves",
            "pay_first_waivers",
        ],
    ),
    (
        "patients",
        "Patients",
        &[
            "patients",
            "patient_contacts",
            "contact_groups",
            "patient_relationships",
            "patient_documents",
            "patient_merges",
            "patient_consents",
            "record_access_grants",
        ],
    ),
    (
        "visits",
        "Visits and records",
        &[
            "encounters",
            "queue_tokens",
            "appointments",
            "clinical_notes",
            "prescriptions",
            "conditions",
            "procedures",
            "allergies",
            "certificates",
            "referrals",
            "order_sets",
            "form_templates",
            "tasks",
        ],
    ),
    ("tests", "Lab and scans", &["lab_orders", "lab_reports", "lab_results", "specimens", "scan_orders", "scan_exams", "scan_reports", "scan_images"]),
    (
        "stock",
        "Pharmacy and stock",
        &[
            "sales",
            "sale_returns",
            "pharmacy_orders",
            "medicines",
            "medicine_barcodes",
            "stock_reservations",
            "stock_batches",
            "stock_movements",
            "goods_receipts",
            "purchase_orders",
            "stock_transfers",
            "suppliers",
        ],
    ),
    ("prices", "Prices", &["services", "service_prices", "health_packages", "lab_tests", "radiology_services"]),
    (
        "people",
        "Staff and settings",
        &[
            "users",
            "user_roles",
            "role_permissions",
            "organization_settings",
            "clinics",
            "practitioners",
            "devices",
            "fhir_keys",
            "help_sessions",
            "data_exports",
            "booking_forms",
            "shifts",
            "staff_shifts",
            "attendance",
            "attendance_requests",
        ],
    ),
];

/// Rows that only repeat another entry (the lines of a bill, the parts of a payment).
const PARTS: &[&str] = &[
    "invoice_items",
    "payment_allocations",
    "sale_items",
    "prescription_items",
    "notifications",
    "app_notifications",
    "user_clinics",
    "whatsapp_messages",
    "booking_form_versions",
    // Every check in and out is in Staff; what a manager writes is noted as "attendance".
    "attendance_punches",
    "attendance_refusals",
];

/// "invoices" → "bill". Other tables: their own name without the underscores.
fn thing(table: &str) -> String {
    match table {
        "invoices" => "bill",
        "cash_shifts" => "cash drawer",
        "payment_accounts" => "bank or cash account",
        "account_moves" => "money moved",
        "pay_first_waivers" => "go-ahead without payment",
        "contact_groups" => "family name",
        "encounters" => "visit",
        "queue_tokens" => "token",
        "appointments" => "booking",
        "conditions" => "diagnosis",
        "allergies" => "allergy",
        "medicine_barcodes" => "barcode",
        "stock_reservations" => "medicine kept aside",
        "practitioners" => "doctor",
        "users" => "staff member",
        "user_roles" => "staff role",
        "role_permissions" => "role's permissions",
        "organization_settings" => "setting",
        "stock_batches" => "stock batch",
        "record_access_grants" => "another clinic's record, with a reason",
        "form_templates" => "note form",
        "help_sessions" => "this company to help",
        "data_exports" => "a data export",
        "booking_forms" => "booking steps",
        "staff_shifts" => "staff member's shift",
        "attendance_requests" => "attendance correction",
        "services" => "service",
        "service_prices" => "clinic price",
        "organizations" => "organisation",
        t => {
            let t = t.replace('_', " ");
            return match t.strip_suffix("ies") {
                Some(s) => format!("{s}y"),
                None => t.strip_suffix('s').map(str::to_owned).unwrap_or(t),
            };
        }
    }
    .to_owned()
}

fn verb(table: &str, op: &str, data: &Value) -> &'static str {
    let removed = data.get("deleted_at").is_some_and(|v| !v.is_null());
    match op {
        _ if removed => "removed",
        "insert" if table == "record_access_grants" => "opened",
        "insert" => "added",
        "issue" | "make" => "made",
        "open" => "opened",
        "delete" | "remove" => "removed",
        "void" => "cancelled",
        _ => "changed",
    }
}

const MONEY: &[&str] =
    &["amount", "total", "price", "default_price", "paid_more", "balance", "opening_float", "counted_cash", "credit_limit", "mrp", "refunded"];

/// The few plain facts in the entry. Ids, times and codes meant for the program are left out, and so is anything a
/// clinician wrote: that is read in the record, where opening it is noted.
fn detail(table: &str, row_id: &str, data: &Value) -> String {
    if table == "organization_settings" {
        return row_id.replace(['.', '_'], " ");
    }
    if let ("help_sessions" | "data_exports", Some(d)) = (table, data["detail"].as_str()) {
        return d.to_owned();
    }
    let clinical = KINDS.iter().any(|k| matches!(k.0, "visits" | "tests") && k.2.contains(&table));
    let Some(o) = data.as_object() else { return String::new() };
    // The name comes from `names`; program codes and most flags say nothing to people.
    const NOT: [&str; 7] = ["id", "name", "full_name", "invoice_no", "receipt_no", "code", "sort"];
    const ENDS: [&str; 7] = ["_id", "_ids", "_at", "_by", "_key", "_hash", "_sealed"];
    let skip = |k: &str| NOT.contains(&k) || k.starts_with("is_") || ENDS.iter().any(|e| k.ends_with(e));
    let mut keys: Vec<(&String, &Value)> = o.iter().collect();
    keys.sort_by_key(|(k, _)| !MONEY.contains(&k.as_str()));
    let mut out = vec![];
    for (k, v) in keys {
        if k == "is_active" {
            out.push(if v.as_i64() == Some(0) { "not in use" } else { "in use" }.to_owned());
            continue;
        }
        if skip(k) || (clinical && !matches!(k.as_str(), "status" | "number" | "token_no" | "visit_date" | "date")) {
            continue;
        }
        let shown = match v {
            Value::Number(n) if MONEY.contains(&k.as_str()) => n.as_i64().map(|n| Paise(n).to_string()).unwrap_or_default(),
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.chars().take(80).collect(),
            Value::Bool(b) => if *b { "yes" } else { "no" }.to_owned(),
            _ => continue,
        };
        if !shown.is_empty() {
            out.push(format!("{} {shown}", k.replace('_', " ").replace("default price", "price")));
        }
        if out.len() == 4 {
            break;
        }
    }
    out.join(", ")
}

/// Tables whose rows have a name people know: (table, how to read it from row `t`).
const NAMED: [(&str, &str); 19] = [
    ("services", "SELECT t.id, t.name FROM services t"),
    ("service_prices", "SELECT t.id, s.name FROM service_prices t JOIN services s ON s.id = t.service_id"),
    ("health_packages", "SELECT t.id, t.name FROM health_packages t"),
    ("lab_tests", "SELECT t.id, t.name FROM lab_tests t"),
    ("medicines", "SELECT t.id, t.name FROM medicines t"),
    ("suppliers", "SELECT t.id, t.name FROM suppliers t"),
    ("clinics", "SELECT t.id, t.name FROM clinics t"),
    ("users", "SELECT t.id, t.name FROM users t"),
    ("user_roles", "SELECT t.id, u.name FROM user_roles t JOIN users u ON u.id = t.user_id"),
    ("shifts", "SELECT t.id, t.name FROM shifts t"),
    ("staff_shifts", "SELECT t.id, u.name FROM staff_shifts t JOIN users u ON u.id = t.user_id"),
    ("attendance", "SELECT t.id, t.name FROM users t"),
    ("attendance_requests", "SELECT t.id, u.name FROM attendance_requests t JOIN users u ON u.id = t.user_id"),
    ("practitioners", "SELECT t.id, t.name FROM practitioners t"),
    ("patients", "SELECT t.id, t.full_name FROM patients t"),
    ("invoices", "SELECT t.id, COALESCE(t.invoice_no, 'not issued yet') FROM invoices t"),
    ("payments", "SELECT t.id, t.receipt_no FROM payments t"),
    ("encounters", "SELECT t.id, p.full_name FROM encounters t JOIN patients p ON p.id = t.patient_id"),
    ("appointments", "SELECT t.id, p.full_name FROM appointments t JOIN patients p ON p.id = t.patient_id"),
];

type Row = (i64, Option<String>, String, String, String, String);

async fn names(db: &Db, rows: &[Row]) -> Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    for (table, read) in NAMED {
        let ids: Vec<&String> = rows.iter().filter(|r| r.2 == table).map(|r| &r.3).collect();
        if ids.is_empty() {
            continue;
        }
        let q = db.sql(&format!("{read} WHERE t.id IN ({})", vec!["?"; ids.len()].join(", ")));
        let mut q = sqlx::query_as::<_, (String, String)>(&q);
        for i in ids {
            q = q.bind(i);
        }
        out.extend(q.fetch_all(db.pool()).await?);
    }
    Ok(out)
}

pub const PAGE: usize = 60;

pub async fn list(db: &Db, f: &Filter) -> Result<Vec<Entry>> {
    let mut clauses = vec![format!("l.table_name NOT IN ({})", vec!["?"; PARTS.len()].join(", "))];
    let mut texts: Vec<String> = PARTS.iter().map(|p| (*p).to_owned()).collect();
    if !f.kind.is_empty() {
        let k = KINDS.iter().find(|k| k.0 == f.kind).ok_or_else(|| StoreError::Invalid("Unknown kind".into()))?;
        clauses.push(format!("l.table_name IN ({})", vec!["?"; k.2.len()].join(", ")));
        texts.extend(k.2.iter().map(|t| (*t).to_owned()));
    }
    if f.kind.is_empty() && f.user_id.is_empty() {
        // Messages going out are ClinicFlow's own work, not a change someone made.
        clauses.push("(l.user_id IS NOT NULL OR l.table_name NOT IN ('whatsapp_conversations', 'patient_messages'))".into());
    }
    if !f.user_id.is_empty() {
        clauses.push("l.user_id = ?".into());
        texts.push(f.user_id.clone());
    }
    let (mut from, mut to) = (0, i64::MAX);
    if !f.day.is_empty() {
        let start = crate::db::day_ms(&f.day);
        if start == 0 {
            return Err(StoreError::Invalid("Pick a day".into()));
        }
        // A clock value is the time in its upper bits.
        (from, to) = (start << 16, (start + 86_400_000) << 16);
    }
    if let Some(b) = f.before {
        to = to.min(b);
    }
    let q = db.sql(&format!(
        "SELECT l.hlc, COALESCE(u.name, l.user_id), l.table_name, l.row_id, l.op, l.data FROM change_log l LEFT JOIN users u ON u.id = l.user_id \
         WHERE {} AND l.hlc >= ? AND l.hlc < ? ORDER BY l.hlc DESC LIMIT {PAGE}",
        clauses.join(" AND ")
    ));
    let mut q = sqlx::query_as::<_, Row>(&q);
    for t in &texts {
        q = q.bind(t);
    }
    let rows = q.bind(from).bind(to).fetch_all(db.pool()).await?;
    let names = names(db, &rows).await?;
    Ok(rows
        .into_iter()
        .map(|(hlc, who, table, row, op, data)| {
            let data: Value = serde_json::from_str(&data).unwrap_or_default();
            let who = who.map(|w| w.strip_prefix(crate::help::TEAM).map(|n| format!("ClinicFlow team ({n})")).unwrap_or(w));
            let facts = Some(detail(&table, &row, &data)).filter(|d| !d.is_empty());
            let detail = names.get(&row).cloned().into_iter().chain(facts).collect::<Vec<_>>().join(", ");
            Entry { at: hlc >> 16, key: hlc, who, what: format!("{} {}", verb(&table, &op, &data), thing(&table)), detail }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn says_it_plainly() {
        assert_eq!(thing("invoices"), "bill");
        assert_eq!(thing("lab_orders"), "lab order");
        assert_eq!(thing("allergies"), "allergy");
        assert_eq!(verb("bills", "update", &json!({"deleted_at": 5})), "removed");
        assert_eq!(detail("invoices", "x", &json!({"invoice_no": "PMN/1", "patient_id": "p", "total": 15000})), "total ₹150.00");
        assert_eq!(detail("clinical_notes", "x", &json!({"text": "private", "status": "final"})), "status final");
        let d = json!({"category": "Other", "is_active": 0, "is_practitioner_fee": 1, "default_price": 100});
        assert_eq!(detail("services", "x", &d), "price ₹1.00, category Other, not in use");
    }
}
