//! Demo data for local use and screenshots (`--demo`). Runs only on an empty database.

use super::{auth, billing, encounters, patients};
use crate::{Db, Result, Tx, now_ms};
use clinicflow_domain::roles::Role;
use serde_json::json;
use std::collections::HashMap;

pub const PASSWORD: &str = "demo1234";

/// Insert a synced row: `cols` without the sync columns, `vals` bound in order; sync columns are added here.
pub(crate) async fn put(tx: &mut Tx, table: &str, cols: &str, vals: Vec<serde_json::Value>) -> Result<()> {
    let marks = vec!["?"; vals.len()].join(", ");
    let q = tx.sql(&format!("INSERT INTO {table} ({cols}, version, updated_at, updated_by_device) VALUES ({marks}, 1, ?, ?)"));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q);
    for v in &vals {
        query = match v {
            serde_json::Value::Null => query.bind(None::<String>),
            serde_json::Value::Bool(b) => query.bind(*b as i64),
            serde_json::Value::Number(n) => query.bind(n.as_i64().unwrap_or(0)),
            serde_json::Value::String(s) => query.bind(s.clone()),
            other => query.bind(other.to_string()),
        };
    }
    query.bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    let id = vals.first().and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    tx.log(table, &id, "insert", &json!({"demo": true})).await
}

/// Logins added to the demo after it was first made (seed runs only on an empty database).
pub async fn top_up(db: &Db) -> Result<()> {
    let users: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM users").fetch_one(db.pool()).await?;
    if users == 0 {
        return Ok(());
    }
    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY code LIMIT 1").fetch_one(db.pool()).await?;
    for (email, name, role) in [
        ("lab@demo", "Sajna", Role::LabTechnician),
        ("labhead@demo", "Reshma", Role::LabManager),
        ("scan@demo", "Bindu", Role::RadiologyTechnician),
        ("radiologist@demo", "Dr. Joseph Kurian", Role::Radiologist),
        ("pharmacyhead@demo", "Faisal", Role::PharmacyManager),
        ("accounts@demo", "Meera", Role::Accountant),
        ("billing@demo", "Anitha", Role::BillingStaff),
    ] {
        let have: i64 = sqlx::query_scalar(&db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM users WHERE email = ?")).bind(email).fetch_one(db.pool()).await?;
        if have == 0 {
            let mut tx = db.begin().await?;
            auth::create_user(&mut tx, email, name, role, PASSWORD, Some(&clinic)).await?;
            tx.commit().await?;
        }
    }
    Ok(())
}

pub async fn seed(db: &Db) -> Result<bool> {
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(db.pool()).await?;
    if users > 0 {
        return Ok(false);
    }
    let mut tx = db.begin().await?;
    let now = now_ms();
    tx.set_setting("organization.code", "ASC").await?;
    tx.set_setting("organization.name", "Al Shifa Clinics").await?;
    let clinic = clinicflow_domain::new_id();
    put(
        &mut tx,
        "clinics",
        "id, code, name, address, phone_e164, timezone, token_settings, status, created_at",
        vec![
            json!(clinic),
            json!("PMN"),
            json!("Al Shifa Clinic"),
            json!(r#"{"city":"Perinthalmanna","state":"Kerala"}"#),
            json!("+914933000000"),
            json!("Asia/Kolkata"),
            json!(r#"{"pad":2,"call_order":"booked"}"#),
            json!("active"),
            json!(now),
        ],
    )
    .await?;

    let mut user_ids = HashMap::new();
    for (email, name, role) in [
        ("owner@demo", "Owner", Role::CompanyAdmin),
        ("admin@demo", "Clinic admin", Role::ClinicAdmin),
        ("reception@demo", "Anu", Role::Receptionist),
        ("pharmacy@demo", "Shibu", Role::Pharmacist),
        ("doctor@demo", "Dr. Anu Mathew", Role::Doctor),
        ("nurse@demo", "Nisha", Role::Nurse),
        ("lab@demo", "Sajna", Role::LabTechnician),
        ("labhead@demo", "Reshma", Role::LabManager),
        ("scan@demo", "Bindu", Role::RadiologyTechnician),
        ("radiologist@demo", "Dr. Joseph Kurian", Role::Radiologist),
        ("pharmacyhead@demo", "Faisal", Role::PharmacyManager),
        ("accounts@demo", "Meera", Role::Accountant),
        ("billing@demo", "Anitha", Role::BillingStaff),
    ] {
        user_ids.insert(email, auth::create_user(&mut tx, email, name, role, PASSWORD, Some(&clinic)).await?);
    }

    let mut docs = Vec::new();
    for (name, spec, fee, user) in [
        ("Dr. Anu Mathew", "General medicine", 30_000, Some(user_ids["doctor@demo"].clone())),
        ("Dr. Hari Krishnan", "Paediatrics", 30_000, None),
        ("Dr. Sana Ibrahim", "Gynaecology", 40_000, None),
    ] {
        let id = clinicflow_domain::new_id();
        put(&mut tx, "practitioners", "id, user_id, name, speciality, status", vec![json!(id), json!(user), json!(name), json!(spec), json!("active")]).await?;
        put(
            &mut tx,
            "practitioner_clinics",
            "id, practitioner_id, clinic_id, consultation_fee, follow_up_fee, follow_up_days, is_bookable_online, booking_window_days, is_active",
            vec![json!(clinicflow_domain::new_id()), json!(id), json!(clinic), json!(fee), json!(15_000), json!(7), json!(1), json!(30), json!(1)],
        )
        .await?;
        // Hours Monday–Saturday: time slots in the morning, a token session in the evening (Bookings).
        for weekday in 1..=6 {
            for (start, end, mode, minutes, max) in [("09:00", "13:00", "slot", 15, 0), ("17:00", "20:00", "token", 10, 30)] {
                let mut cols =
                    "id, practitioner_id, clinic_id, weekday, start_time, end_time, slot_minutes, capacity_per_slot, booking_mode, is_active".to_owned();
                let mut vals = vec![
                    json!(clinicflow_domain::new_id()),
                    json!(id),
                    json!(clinic),
                    json!(weekday),
                    json!(start),
                    json!(end),
                    json!(minutes),
                    json!(1),
                    json!(mode),
                    json!(1),
                ];
                // A NULL is sent as text, which Postgres refuses for a number column: leave max_bookings out instead.
                if max > 0 {
                    cols.push_str(", max_bookings");
                    vals.push(json!(max));
                }
                put(&mut tx, "practitioner_schedules", &cols, vals).await?;
            }
        }
        docs.push(id);
    }

    let mut svc = HashMap::new();
    for (code, name, cat, module, rupees, gst, fee) in [
        ("CONSULT", "Consultation", "Consultation", "doctor", 300, 0, 1),
        ("CONS-FU", "Consultation, follow-up", "Consultation", "doctor", 150, 0, 1),
        ("CONS-SP", "Consultation, specialist", "Consultation", "doctor", 400, 0, 1),
        ("ECG", "ECG", "Procedures", "doctor", 250, 0, 1),
        ("DRESS", "Dressing", "Procedures", "reception", 150, 0, 0),
        ("INJ", "Injection", "Procedures", "reception", 100, 0, 0),
        ("NEB", "Nebulisation", "Procedures", "reception", 200, 0, 0),
        ("HBA1C", "HbA1c", "Lab", "laboratory", 450, 0, 0),
        ("LIPID", "Lipid profile", "Lab", "laboratory", 600, 0, 0),
        ("CBC", "CBC", "Lab", "laboratory", 300, 0, 0),
        ("KFT", "Kidney function", "Lab", "laboratory", 550, 0, 0),
        ("FBS", "Fasting sugar", "Lab", "laboratory", 80, 0, 0),
        ("XR-CH", "Chest X-ray", "Scans", "radiology", 600, 0, 0),
        ("US-AB", "Ultrasound abdomen", "Scans", "radiology", 1200, 0, 0),
        ("PKG-B", "Health check, basic", "Packages", "billing", 1999, 0, 0),
        ("CERT", "Medical certificate", "Other", "doctor", 200, 18, 1),
        ("COPY", "Report copy", "Other", "billing", 50, 18, 0),
    ] {
        let id = clinicflow_domain::new_id();
        put(
            &mut tx,
            "services",
            "id, code, name, category, module, default_price, tax_rate, is_practitioner_fee, is_active",
            vec![json!(id), json!(code), json!(name), json!(cat), json!(module), json!(rupees * 100), json!(gst), json!(fee), json!(1)],
        )
        .await?;
        svc.insert(name, id);
    }
    for (code, name, kind) in [("STAR", "Star Health insurance", "insurance"), ("KSEB", "KSEB staff scheme", "corporate")] {
        put(
            &mut tx,
            "credit_accounts",
            "id, code, name, type, credit_limit, credit_days, is_active",
            vec![json!(clinicflow_domain::new_id()), json!(code), json!(name), json!(kind), json!(5_000_000), json!(30), json!(1)],
        )
        .await?;
    }

    // The clinic's pharmacy store and its sellable shelf.
    let wh = clinicflow_domain::new_id();
    put(
        &mut tx,
        "warehouses",
        "id, clinic_id, code, name, type, is_active",
        vec![json!(wh), json!(clinic), json!("PMN-PH"), json!("Pharmacy"), json!("clinic_store"), json!(1)],
    )
    .await?;
    let loc = clinicflow_domain::new_id();
    put(
        &mut tx,
        "inventory_locations",
        "id, warehouse_id, code, name, is_sellable, is_default, is_active",
        vec![json!(loc), json!(wh), json!("SHELF"), json!("Counter shelf"), json!(1), json!(1), json!(1)],
    )
    .await?;

    let mut med = HashMap::new();
    for (code, name, generic, form, pack, unit, mrp, sched, batch, exp, stock) in [
        ("TEL40", "Telmisartan 40 mg", "Telmisartan", "tablet", 10, "tab", 985, "h", "TL2408", "2027-08-31", 46),
        ("AML5", "Amlodipine 5 mg", "Amlodipine", "tablet", 10, "tab", 310, "h", "AM2402", "2027-02-28", 120),
        ("MET500", "Metformin 500 mg", "Metformin", "tablet", 10, "tab", 224, "h", "MF2311", "2027-03-31", 180),
        ("MET1000SR", "Metformin 1000 mg SR", "Metformin", "tablet", 10, "tab", 412, "h", "MS2405", "2028-01-31", 60),
        ("GLM1", "Glimepiride 1 mg", "Glimepiride", "tablet", 10, "tab", 420, "h", "GL2312", "2027-01-31", 40),
        ("ATV10", "Atorvastatin 10 mg", "Atorvastatin", "tablet", 10, "tab", 760, "h", "AT2406", "2027-06-30", 90),
        ("DOLO650", "Paracetamol 650 mg (Dolo)", "Paracetamol", "tablet", 15, "tab", 206, "otc", "DL2409", "2027-09-30", 300),
        ("CTZ10", "Cetirizine 10 mg", "Cetirizine", "tablet", 10, "tab", 180, "otc", "CT2407", "2027-07-31", 200),
        ("PAN40", "Pantoprazole 40 mg", "Pantoprazole", "tablet", 15, "tab", 950, "h", "PN2403", "2027-03-31", 75),
        ("AZI500", "Azithromycin 500 mg", "Azithromycin", "tablet", 3, "tab", 2350, "h1", "AZ2405", "2027-05-31", 30),
        ("ORS", "ORS sachet", "Oral rehydration salts", "sachet", 1, "sachet", 2100, "otc", "OR2401", "2027-01-31", 50),
    ] {
        let id = clinicflow_domain::new_id();
        put(
            &mut tx,
            "medicines",
            "id, code, name, generic_name, form, pack_size, unit, tax_rate, schedule, requires_prescription, storage, reorder_level, reorder_quantity, default_mrp, is_active",
            vec![
                json!(id),
                json!(code),
                json!(name),
                json!(generic),
                json!(form),
                json!(pack),
                json!(unit),
                json!(12),
                json!(sched),
                json!(sched != "otc"),
                json!("normal"),
                json!(pack * 2),
                json!(pack * 10),
                json!(mrp),
                json!(1),
            ],
        )
        .await?;
        let b = clinicflow_domain::new_id();
        put(
            &mut tx,
            "stock_batches",
            "id, medicine_id, batch_no, expiry_date, mrp, purchase_price, status",
            vec![json!(b), json!(id), json!(batch), json!(exp), json!(mrp), json!(mrp * 7 / 10), json!("active")],
        )
        .await?;
        put(
            &mut tx,
            "stock",
            "id, location_id, batch_id, medicine_id, qty_available, qty_reserved, qty_damaged, qty_quarantine, qty_in_transit",
            vec![json!(clinicflow_domain::new_id()), json!(loc), json!(b), json!(id), json!(stock), json!(0), json!(0), json!(0), json!(0)],
        )
        .await?;
        put(
            &mut tx,
            "stock_movements",
            "id, location_id, batch_id, medicine_id, type, bucket, quantity, balance_after, reason, created_at",
            vec![
                json!(clinicflow_domain::new_id()),
                json!(loc),
                json!(b),
                json!(id),
                json!("opening_stock"),
                json!("available"),
                json!(stock),
                json!(stock),
                json!("Demo"),
                json!(now),
            ],
        )
        .await?;
        med.insert(name, id);
    }

    // Today's patients.
    let mut pids = Vec::new();
    for (name, phone, age, sex, flags) in [
        ("Sreejith P.", "9800000001", 41, "M", vec!["Diabetic"]),
        ("Abdul Salam", "9800000002", 58, "M", vec!["Diabetic"]),
        ("Lakshmi Devi", "9800000003", 29, "F", vec![]),
        ("Joseph Varghese", "9800000004", 70, "M", vec![]),
    ] {
        let p = patients::create(
            &mut tx,
            &patients::NewPatient {
                name: name.into(),
                phone: Some(phone.into()),
                age: Some(age),
                gender: Some(sex.into()),
                flags: flags.into_iter().map(String::from).collect(),
                ..Default::default()
            },
            Some(&clinic),
            None,
        )
        .await?;
        pids.push(p.id);
    }
    let reception = user_ids["reception@demo"].clone();
    let doctor = user_ids["doctor@demo"].clone();
    let ch = |n: &str| encounters::ChargeIn { service_id: svc[n].clone(), qty: 1 };
    let check_in = |patient: usize, doc: usize, reason: &str, pay_first: bool, charges: Vec<encounters::ChargeIn>| encounters::CheckIn {
        patient_id: pids[patient].clone(),
        practitioner_id: docs[doc].clone(),
        clinic_id: None,
        reason: reason.into(),
        pay_first,
        charges,
        follow_up: false,
    };
    let med_in = |id: Option<&str>, name: &str, m: i64, n: i64, d: i64, days: i64, note: &str| encounters::MedicineIn {
        medicine_id: id.map(|k| med[k].clone()),
        medicine_name: name.into(),
        morning: m,
        noon: n,
        night: d,
        duration_days: days,
        instructions: note.into(),
    };
    let v1 = encounters::check_in(&mut tx, &check_in(0, 0, "Sugar review", false, vec![ch("Consultation")]), Some(&reception)).await?;
    encounters::finish(
        &mut tx,
        &v1.id,
        &encounters::Finish {
            charges: vec![ch("HbA1c"), ch("Lipid profile")],
            medicines: vec![
                med_in(Some("Telmisartan 40 mg"), "Telmisartan 40 mg", 1, 0, 0, 30, "After food"),
                med_in(Some("Metformin 500 mg"), "Metformin 500 mg", 1, 0, 1, 30, "After food"),
                med_in(None, "Dolo 650", 1, 0, 1, 5, "When fever"),
            ],
        },
        Some(&doctor),
    )
    .await?;
    let v2 = encounters::check_in(&mut tx, &check_in(1, 0, "BP", false, vec![ch("Consultation")]), Some(&reception)).await?;
    encounters::finish(&mut tx, &v2.id, &encounters::Finish { charges: vec![ch("ECG")], medicines: vec![] }, Some(&doctor)).await?;
    encounters::check_in(&mut tx, &check_in(2, 2, "Booked online", true, vec![ch("Consultation, specialist")]), Some(&reception)).await?;
    encounters::check_in(&mut tx, &check_in(3, 1, "Stomach pain", false, vec![ch("Ultrasound abdomen"), ch("Kidney function")]), Some(&reception)).await?;

    // An earlier invoice still due for Abdul Salam (₹1,150), from the lab on 14 Dec.
    let lines = vec![billing::LineIn {
        line: clinicflow_domain::billing::Line {
            name: "Lipid profile + HbA1c + Fasting sugar".into(),
            unit_price: clinicflow_domain::Paise(115_000),
            qty: 1,
            gst_pct: 0,
            price_includes_gst: false,
        },
        service_id: None,
        medicine_id: None,
        batch_id: None,
        practitioner_id: None,
        health_package_id: None,
    }];
    let header = billing::Header {
        source_module: "laboratory",
        clinic_id: &clinic,
        patient_id: Some(&pids[1]),
        encounter_id: None,
        credit_account_id: None,
        discount_pct: 0,
        user_id: &reception,
    };
    let (inv, _, _) = billing::issue_invoice(&mut tx, None, &header, &lines).await?;
    sqlx::query(&tx.sql("UPDATE invoices SET visit_date = '2026-12-14' WHERE id = ?")).bind(&inv).execute(&mut *tx.tx).await?;
    tx.log("demo", "seed", "insert", &json!({"clinic": clinic})).await?;
    tx.commit().await?;
    Ok(true)
}
