//! Settings › Export data (today's DataExport; mock-up plans-export-help.html): the company's own data as CSV files
//! that open in Excel. Read in pages, so a big company never fills the memory with rows.

use crate::{Db, Result, StoreError};
use clinicflow_domain::booking::add_days;
use sqlx::Row;

enum As {
    Text,
    /// Paise, shown in rupees.
    Money,
    /// Milliseconds, shown in India time.
    Time,
    YesNo,
    /// A whole number of thousandths or tenths.
    Parts(u32),
}
use As::{Money, Parts, Text, Time, YesNo};

type Column = (&'static str, &'static str, As);

pub struct Set {
    pub key: &'static str,
    pub label: &'static str,
    /// The module it belongs to, if any.
    pub module: Option<&'static str>,
    /// (file, tables with `t` as the main one, columns)
    files: &'static [(&'static str, &'static str, &'static [Column])],
}

const PATIENT: &str = "LEFT JOIN patients p ON p.id = t.patient_id LEFT JOIN clinics c ON c.id = t.clinic_id";
/// Swapped for [`PATIENT`]: a constant list cannot join text.
const P: &str = "{patient}";

pub const SETS: &[Set] = &[
    Set {
        key: "patients",
        label: "Patients",
        module: None,
        files: &[(
            "patients",
            "patients t LEFT JOIN patients m ON m.id = t.merged_into_id LEFT JOIN clinics c ON c.id = t.registered_clinic_id",
            &[
                ("mrn", "t.mrn", Text),
                ("name", "t.full_name", Text),
                ("gender", "t.gender", Text),
                ("birth_date", "t.birth_date", Text),
                ("birth_date_estimated", "t.birth_date_estimated", YesNo),
                ("phone", "t.phone_e164", Text),
                ("email", "t.email", Text),
                ("address", "t.address", Text),
                ("status", "t.status", Text),
                ("merged_into_mrn", "m.mrn", Text),
                ("clinic", "c.name", Text),
                ("registered_at", "t.created_at", Time),
            ],
        )],
    },
    Set {
        key: "visits",
        label: "Visits and bookings",
        module: None,
        files: &[
            (
                "visits",
                "encounters t LEFT JOIN practitioners d ON d.id = t.practitioner_id {patient}",
                &[
                    ("visit_no", "t.encounter_no", Text),
                    ("date", "t.visit_date", Text),
                    ("clinic", "c.name", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("doctor", "d.name", Text),
                    ("type", "t.type", Text),
                    ("status", "t.status", Text),
                    ("arrived_at", "t.arrived_at", Time),
                    ("ended_at", "t.ended_at", Time),
                ],
            ),
            (
                "bookings",
                "appointments t LEFT JOIN practitioners d ON d.id = t.practitioner_id {patient}",
                &[
                    ("booking_no", "t.appointment_no", Text),
                    ("starts_at", "t.starts_at", Text),
                    ("clinic", "c.name", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("doctor", "d.name", Text),
                    ("token", "t.token_number", Text),
                    ("source", "t.source", Text),
                    ("status", "t.status", Text),
                    ("cancellation_reason", "t.cancellation_reason", Text),
                    ("booked_at", "t.created_at", Time),
                ],
            ),
        ],
    },
    Set {
        key: "records",
        label: "Medical records",
        module: None,
        files: &[
            (
                "notes",
                "clinical_notes t LEFT JOIN practitioners d ON d.id = t.practitioner_id LEFT JOIN encounters e ON e.id = t.encounter_id {patient}",
                &[
                    ("visit_no", "e.encounter_no", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("doctor", "d.name", Text),
                    ("complaint", "t.chief_complaint", Text),
                    ("history", "t.history", Text),
                    ("examination", "t.examination", Text),
                    ("assessment", "t.assessment", Text),
                    ("plan", "t.plan", Text),
                    ("advice", "t.advice", Text),
                    ("status", "t.status", Text),
                    ("version", "t.note_version", Text),
                    ("written_at", "t.created_at", Time),
                ],
            ),
            (
                "diagnoses",
                "conditions t LEFT JOIN patients p ON p.id = t.patient_id LEFT JOIN encounters e ON e.id = t.encounter_id",
                &[
                    ("visit_no", "e.encounter_no", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("diagnosis", "t.text", Text),
                    ("code", "t.code", Text),
                    ("code_system", "t.code_system", Text),
                    ("status", "t.clinical_status", Text),
                    ("main", "t.is_primary", YesNo),
                    ("written_at", "t.created_at", Time),
                ],
            ),
            (
                "procedures",
                "procedures t LEFT JOIN patients p ON p.id = t.patient_id LEFT JOIN encounters e ON e.id = t.encounter_id LEFT JOIN users u ON u.id = t.performer_user_id",
                &[
                    ("visit_no", "e.encounter_no", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("procedure", "t.text", Text),
                    ("code", "t.code", Text),
                    ("note", "t.note", Text),
                    ("done_by", "u.name", Text),
                    ("done_at", "t.performed_at", Time),
                ],
            ),
            (
                "tasks",
                "tasks t LEFT JOIN patients p ON p.id = t.patient_id LEFT JOIN users o ON o.id = t.owner_user_id LEFT JOIN users c ON c.id = t.created_by LEFT JOIN users d ON d.id = t.completed_by",
                &[
                    ("task", "t.title", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("for_person", "o.name", Text),
                    ("for_role", "t.owner_role", Text),
                    ("due", "t.due_on", Text),
                    ("status", "t.status", Text),
                    ("given_by", "c.name", Text),
                    ("given_at", "t.created_at", Time),
                    ("done_by", "d.name", Text),
                    ("done_at", "t.completed_at", Time),
                ],
            ),
            (
                "allergies",
                "allergies t LEFT JOIN patients p ON p.id = t.patient_id",
                &[
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("allergen", "t.allergen", Text),
                    ("reaction", "t.reaction", Text),
                    ("seriousness", "t.criticality", Text),
                    ("status", "t.clinical_status", Text),
                    ("written_at", "t.created_at", Time),
                ],
            ),
            (
                "vitals",
                "observations t {patient}",
                &[
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("what", "t.code", Text),
                    ("value", "t.value_tenths", Parts(1)),
                    ("unit", "t.unit", Text),
                    ("measured_at", "t.effective_at", Time),
                ],
            ),
            (
                "prescriptions",
                "prescription_items t JOIN prescriptions r ON r.id = t.prescription_id LEFT JOIN patients p ON p.id = r.patient_id \
                 LEFT JOIN practitioners d ON d.id = r.practitioner_id",
                &[
                    ("prescription_no", "r.prescription_no", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("doctor", "d.name", Text),
                    ("medicine", "t.medicine_name", Text),
                    ("strength", "t.strength", Text),
                    ("form", "t.form", Text),
                    ("frequency", "t.frequency", Text),
                    ("timing", "t.timing", Text),
                    ("days", "t.duration_days", Text),
                    ("quantity", "t.quantity", Text),
                    ("instructions", "t.instructions", Text),
                    ("status", "r.status", Text),
                    ("issued_at", "r.issued_at", Time),
                ],
            ),
        ],
    },
    Set {
        key: "lab",
        label: "Lab results",
        module: Some("laboratory"),
        files: &[(
            "lab_results",
            "lab_results t JOIN lab_orders o ON o.id = t.lab_order_id LEFT JOIN lab_tests x ON x.id = t.lab_test_id \
             LEFT JOIN patients p ON p.id = o.patient_id LEFT JOIN clinics c ON c.id = o.clinic_id",
            &[
                ("order_no", "o.order_no", Text),
                ("clinic", "c.name", Text),
                ("mrn", "p.mrn", Text),
                ("patient", "p.full_name", Text),
                ("test", "x.name", Text),
                ("value", "t.value_milli", Parts(3)),
                ("text", "t.value_text", Text),
                ("unit", "t.unit", Text),
                ("flag", "t.flag", Text),
                ("status", "t.status", Text),
                ("verified_at", "t.verified_at", Time),
            ],
        )],
    },
    Set {
        key: "scans",
        label: "Scan reports",
        module: Some("radiology"),
        files: &[(
            "scan_reports",
            "scan_reports t JOIN scan_exams x ON x.id = t.scan_exam_id JOIN scan_orders o ON o.id = x.scan_order_id \
             LEFT JOIN radiology_services s ON s.id = x.radiology_service_id LEFT JOIN patients p ON p.id = o.patient_id LEFT JOIN clinics c ON c.id = o.clinic_id",
            &[
                ("order_no", "o.order_no", Text),
                ("clinic", "c.name", Text),
                ("mrn", "p.mrn", Text),
                ("patient", "p.full_name", Text),
                ("scan", "s.name", Text),
                ("version", "t.report_version", Text),
                ("status", "t.status", Text),
                ("findings", "t.findings", Text),
                ("impression", "t.impression", Text),
                ("advice", "t.advice", Text),
                ("signed_at", "t.signed_at", Time),
            ],
        )],
    },
    Set {
        key: "money",
        label: "Bills and payments",
        module: Some("billing"),
        files: &[
            (
                "bills",
                "invoices t {patient}",
                &[
                    ("bill_no", "t.invoice_no", Text),
                    ("date", "t.visit_date", Text),
                    ("clinic", "c.name", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("status", "t.status", Text),
                    ("subtotal", "t.subtotal", Money),
                    ("discount", "t.discount_total", Money),
                    ("tax", "t.tax_total", Money),
                    ("total", "t.total", Money),
                    ("paid", "t.amount_paid", Money),
                    ("refunded", "t.amount_refunded", Money),
                    ("due", "t.balance", Money),
                    ("issued_at", "t.issued_at", Time),
                ],
            ),
            (
                "bill_lines",
                "invoice_items t JOIN invoices i ON i.id = t.invoice_id",
                &[
                    ("bill_no", "i.invoice_no", Text),
                    ("what", "t.description", Text),
                    ("quantity", "t.quantity", Text),
                    ("price", "t.unit_price", Money),
                    ("line_total", "t.total", Money),
                ],
            ),
            (
                "payments",
                "payments t {patient}",
                &[
                    ("receipt_no", "t.receipt_no", Text),
                    ("clinic", "c.name", Text),
                    ("mrn", "p.mrn", Text),
                    ("patient", "p.full_name", Text),
                    ("method", "t.method_code", Text),
                    ("amount", "t.amount", Money),
                    ("refunded", "t.amount_refunded", Money),
                    ("reference", "t.reference", Text),
                    ("status", "t.status", Text),
                    ("paid_at", "t.paid_at", Time),
                ],
            ),
            (
                "refunds",
                "refunds t {patient}",
                &[
                    ("refund_no", "t.refund_no", Text),
                    ("clinic", "c.name", Text),
                    ("mrn", "p.mrn", Text),
                    ("method", "t.method_code", Text),
                    ("amount", "t.amount", Money),
                    ("reason", "t.reason", Text),
                    ("refunded_at", "t.refunded_at", Time),
                ],
            ),
            (
                "expenses",
                "expenses t LEFT JOIN clinics c ON c.id = t.clinic_id",
                &[
                    ("clinic", "c.name", Text),
                    ("status", "t.status", Text),
                    ("category", "t.category", Text),
                    ("paid_to", "t.paid_to", Text),
                    ("amount", "t.amount", Money),
                    ("gst", "t.gst_amount", Money),
                    ("bill_no", "t.bill_no", Text),
                    ("bill_date", "t.bill_day", Text),
                    ("due_date", "t.due_day", Text),
                    ("note", "t.note", Text),
                    ("spent_at", "t.spent_at", Time),
                ],
            ),
        ],
    },
    Set {
        key: "pharmacy",
        label: "Medicines, stock and sales",
        module: Some("pharmacy"),
        files: &[
            (
                "stock",
                "stock t JOIN medicines m ON m.id = t.medicine_id JOIN stock_batches b ON b.id = t.batch_id LEFT JOIN inventory_locations l ON l.id = t.location_id",
                &[
                    ("location", "l.name", Text),
                    ("code", "m.code", Text),
                    ("medicine", "m.name", Text),
                    ("batch", "b.batch_no", Text),
                    ("expiry", "b.expiry_date", Text),
                    ("mrp", "b.mrp", Money),
                    ("purchase_price", "b.purchase_price", Money),
                    ("available", "t.qty_available", Text),
                    ("reserved", "t.qty_reserved", Text),
                ],
            ),
            (
                "medicines",
                "medicines t",
                &[
                    ("code", "t.code", Text),
                    ("name", "t.name", Text),
                    ("generic_name", "t.generic_name", Text),
                    ("strength", "t.strength", Text),
                    ("form", "t.form", Text),
                    ("hsn", "t.hsn_code", Text),
                    ("gst_percent", "t.tax_rate", Text),
                    ("mrp", "t.default_mrp", Money),
                    ("in_use", "t.is_active", YesNo),
                ],
            ),
            (
                "pharmacy_sales",
                "sale_items t JOIN sales s ON s.id = t.sale_id LEFT JOIN medicines m ON m.id = t.medicine_id LEFT JOIN stock_batches b ON b.id = t.batch_id \
                 LEFT JOIN patients p ON p.id = s.patient_id LEFT JOIN clinics c ON c.id = s.clinic_id",
                &[
                    ("sale_no", "s.sale_no", Text),
                    ("clinic", "c.name", Text),
                    ("mrn", "p.mrn", Text),
                    ("customer", "COALESCE(p.full_name, s.customer_name)", Text),
                    ("medicine", "m.name", Text),
                    ("batch", "b.batch_no", Text),
                    ("quantity", "t.quantity", Text),
                    ("returned", "t.returned_quantity", Text),
                    ("price", "t.unit_price", Money),
                    ("line_total", "t.line_total", Money),
                    ("sold_at", "s.created_at", Time),
                ],
            ),
        ],
    },
    Set {
        key: "setup",
        label: "Clinics, doctors, staff and prices",
        module: None,
        files: &[
            ("clinics", "clinics t", &[("code", "t.code", Text), ("name", "t.name", Text), ("status", "t.status", Text)]),
            (
                "doctors",
                "practitioners t",
                &[
                    ("name", "t.name", Text),
                    ("qualification", "t.qualification", Text),
                    ("speciality", "t.speciality", Text),
                    ("registration_no", "t.registration_no", Text),
                    ("phone", "t.phone", Text),
                    ("status", "t.status", Text),
                ],
            ),
            (
                "staff_roles",
                "user_roles t JOIN users u ON u.id = t.user_id JOIN roles r ON r.id = t.role_id LEFT JOIN clinics c ON c.id = t.clinic_id",
                &[
                    ("name", "u.name", Text),
                    ("email", "u.email", Text),
                    ("phone", "u.phone", Text),
                    ("status", "u.status", Text),
                    ("role", "r.name", Text),
                    ("clinic", "c.name", Text),
                ],
            ),
            (
                "prices",
                "services t",
                &[
                    ("name", "t.name", Text),
                    ("group", "t.category", Text),
                    ("price", "t.default_price", Money),
                    ("gst_percent", "t.tax_rate", Text),
                    ("in_use", "t.is_active", YesNo),
                ],
            ),
        ],
    },
];

const PAGE: usize = 5_000;

/// "2026-12-24 16:40" in India time.
fn india(ms: i64) -> String {
    let m = (ms + 19_800_000).div_euclid(60_000);
    let day = add_days("1970-01-01", m.div_euclid(1_440)).unwrap_or_default();
    format!("{day} {:02}:{:02}", m.rem_euclid(1_440) / 60, m.rem_euclid(60))
}

fn shown(v: Option<String>, how: &As) -> String {
    let Some(v) = v else { return String::new() };
    let n = || v.parse::<i64>().unwrap_or(0);
    match how {
        // A cell that starts like a formula would be run by Excel.
        Text if v.starts_with(['=', '@', '\t', '\r']) || (v.starts_with(['+', '-']) && !v[1..].chars().all(|c| c.is_ascii_digit() || " .-".contains(c))) => {
            format!("'{v}")
        }
        Text => v,
        Money => format!("{}{}.{:02}", if n() < 0 { "-" } else { "" }, n().abs() / 100, n().abs() % 100),
        Time => india(n()),
        YesNo => if n() == 0 { "no" } else { "yes" }.into(),
        Parts(d) => {
            let (n, by) = (n(), 10_i64.pow(*d));
            let s = format!("{}{}.{:0w$}", if n < 0 { "-" } else { "" }, n.abs() / by, n.abs() % by, w = *d as usize);
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
    }
}

fn csv_line(out: &mut String, cells: impl Iterator<Item = String>) {
    for (i, c) in cells.enumerate() {
        if i > 0 {
            out.push(',');
        }
        if c.contains(['"', ',', '\n', '\r']) {
            out.push('"');
            out.push_str(&c.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(&c);
        }
    }
    out.push_str("\r\n");
}

/// The files of the chosen sets, one after another: `part` gets a file's name when it starts, then its text piece by
/// piece. Rows are read by id, so what staff add meanwhile neither repeats nor hides anything.
pub async fn read(db: &Db, keys: &[String], mut part: impl FnMut(Option<&str>, &str) -> Result<()>) -> Result<i64> {
    if keys.is_empty() || keys.iter().any(|k| !SETS.iter().any(|s| s.key == k)) {
        return Err(StoreError::Invalid("Choose what to export".into()));
    }
    let mut total = 0;
    for (file, from, columns) in SETS.iter().filter(|s| keys.iter().any(|k| k == s.key)).flat_map(|s| s.files) {
        let from = from.replace(P, PATIENT);
        let cols: Vec<String> = columns.iter().map(|c| format!("CAST({} AS TEXT)", c.1)).collect();
        let q = db.sql(&format!("SELECT t.id, {} FROM {from} WHERE t.deleted_at IS NULL AND t.id > ? ORDER BY t.id LIMIT {PAGE}", cols.join(", ")));
        // Excel needs the mark at the start to read UTF-8.
        let mut text = String::from("\u{feff}");
        csv_line(&mut text, columns.iter().map(|c| c.0.to_owned()));
        part(Some(file), &text)?;
        let mut after = String::new();
        loop {
            let rows = sqlx::query(&q).bind(&after).fetch_all(db.pool()).await?;
            let mut text = String::new();
            for r in &rows {
                let cells: std::result::Result<Vec<String>, sqlx::Error> =
                    columns.iter().enumerate().map(|(i, c)| Ok(shown(r.try_get::<Option<String>, _>(i + 1)?, &c.2))).collect();
                csv_line(&mut text, cells?.into_iter());
            }
            part(None, &text)?;
            total += rows.len() as i64;
            match rows.last() {
                Some(l) if rows.len() == PAGE => after = l.try_get(0)?,
                _ => break,
            }
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells() {
        let s = |v: &str, how: As| shown(Some(v.into()), &how);
        assert_eq!(s("+91 98000 00001", Text), "+91 98000 00001");
        assert_eq!(s("=1+1", Text), "'=1+1");
        assert_eq!(s("-cmd|x", Text), "'-cmd|x");
        assert_eq!(s("15050", Money), "150.50");
        assert_eq!(s("5200", Parts(3)), "5.2");
        assert_eq!(s("-5", Parts(1)), "-0.5");
        assert_eq!(s("0", YesNo), "no");
        assert_eq!(s("1798110375727", Time), "2026-12-24 16:36");
        let mut o = String::new();
        csv_line(&mut o, ["a,b".to_owned(), "say \"hi\"".into(), "x".into()].into_iter());
        assert_eq!(o, "\"a,b\",\"say \"\"hi\"\"\",x\r\n");
    }
}
