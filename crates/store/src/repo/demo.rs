//! Demo data for local use and screenshots (`--demo`). Runs only on an empty database.

use super::{auth, patients, visits};
use crate::{Db, Result};
use clinicflow_domain::roles::Role;
use serde_json::json;

pub const PASSWORD: &str = "demo1234";

pub async fn seed(db: &Db) -> Result<bool> {
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(db.pool()).await?;
    if users > 0 {
        return Ok(false);
    }
    let mut tx = db.begin().await?;
    let clinic = clinicflow_domain::new_id();
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&tx.sql("INSERT INTO clinics (id, name, town, status, version, updated_at, updated_by_device) VALUES (?, 'Al Shifa Clinic', 'Perinthalmanna', 'active', 1, ?, ?)")).bind(&clinic).bind(hlc).bind(&dev).execute(&mut *tx.tx).await?;

    for (email, name, role) in [
        ("admin@demo", "Clinic admin", Role::Admin),
        ("reception@demo", "Anu", Role::Reception),
        ("pharmacy@demo", "Shibu", Role::Pharmacist),
        ("doctor@demo", "Dr. Anu Mathew", Role::Doctor),
        ("nurse@demo", "Nisha", Role::Nurse),
    ] {
        auth::create_user(&mut tx, email, name, role, PASSWORD, Some(&clinic)).await?;
    }

    let mut docs = Vec::new();
    for (name, spec, letter) in
        [("Dr. Anu Mathew", "General medicine", "A"), ("Dr. Hari Krishnan", "Paediatrics", "B"), ("Dr. Sana Ibrahim", "Gynaecology", "C")]
    {
        let id = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql("INSERT INTO doctors (id, name, speciality, token_letter, clinic_id, active, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 1, 1, ?, ?)"))
            .bind(&id)
            .bind(name)
            .bind(spec)
            .bind(letter)
            .bind(&clinic)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        docs.push(id);
    }

    let mut svc = std::collections::HashMap::new();
    for (name, cat, rupees, gst, share) in [
        ("Consultation", "Consultation", 300, 0, 1),
        ("Consultation, follow-up", "Consultation", 150, 0, 1),
        ("Consultation, specialist", "Consultation", 400, 0, 1),
        ("ECG", "Procedures", 250, 0, 1),
        ("Dressing", "Procedures", 150, 0, 0),
        ("Injection", "Procedures", 100, 0, 0),
        ("Nebulisation", "Procedures", 200, 0, 0),
        ("HbA1c", "Lab", 450, 0, 0),
        ("Lipid profile", "Lab", 600, 0, 0),
        ("CBC", "Lab", 300, 0, 0),
        ("Kidney function", "Lab", 550, 0, 0),
        ("Fasting sugar", "Lab", 80, 0, 0),
        ("Chest X-ray", "Scans", 600, 0, 0),
        ("Ultrasound abdomen", "Scans", 1200, 0, 0),
        ("Health check, basic", "Packages", 1999, 0, 0),
        ("Medical certificate", "Other", 200, 18, 1),
        ("Report copy", "Other", 50, 18, 0),
    ] {
        let id = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql("INSERT INTO services (id, name, category, price, gst_pct, doctor_share, active, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 1, 1, ?, ?)"))
            .bind(&id)
            .bind(name)
            .bind(cat)
            .bind(rupees * 100)
            .bind(gst)
            .bind(share)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        svc.insert(name, id);
    }
    for (name, kind) in [("Star Health insurance", "insurance"), ("KSEB staff scheme", "corporate")] {
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql("INSERT INTO credit_accounts (id, name, kind, credit_days, credit_limit, version, updated_at, updated_by_device) VALUES (?, ?, ?, 30, 5000000, 1, ?, ?)"))
            .bind(clinicflow_domain::new_id())
            .bind(name)
            .bind(kind)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
    }

    let mut med = std::collections::HashMap::new();
    for (name, generic, cat, pack, unit, mrp, sched, batch, exp, stock) in [
        ("Telmisartan 40 mg", "Telmisartan", "BP", 10, "tab", 985, "h", "TL2408", "2027-08-31", 46),
        ("Amlodipine 5 mg", "Amlodipine", "BP", 10, "tab", 310, "h", "AM2402", "2027-02-28", 120),
        ("Metformin 500 mg", "Metformin", "Sugar", 10, "tab", 224, "h", "MF2311", "2027-03-31", 180),
        ("Metformin 1000 mg SR", "Metformin", "Sugar", 10, "tab", 412, "h", "MS2405", "2028-01-31", 60),
        ("Glimepiride 1 mg", "Glimepiride", "Sugar", 10, "tab", 420, "h", "GL2312", "2027-01-31", 40),
        ("Atorvastatin 10 mg", "Atorvastatin", "Heart", 10, "tab", 760, "h", "AT2406", "2027-06-30", 90),
        ("Paracetamol 650 mg (Dolo)", "Paracetamol", "Fever", 15, "tab", 206, "otc", "DL2409", "2027-09-30", 300),
        ("Cetirizine 10 mg", "Cetirizine", "Allergy", 10, "tab", 180, "otc", "CT2407", "2027-07-31", 200),
        ("Pantoprazole 40 mg", "Pantoprazole", "Stomach", 15, "tab", 950, "h", "PN2403", "2027-03-31", 75),
        ("Azithromycin 500 mg", "Azithromycin", "Antibiotic", 3, "tab", 2350, "h1", "AZ2405", "2027-05-31", 30),
        ("ORS sachet", "Oral rehydration salts", "Fever", 1, "sachet", 2100, "otc", "OR2401", "2027-01-31", 50),
    ] {
        let id = clinicflow_domain::new_id();
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&tx.sql("INSERT INTO medicines (id, name, generic, category, pack_size, unit, mrp_per_unit, gst_pct, schedule, active, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, 12, ?, 1, 1, ?, ?)"))
            .bind(&id)
            .bind(name)
            .bind(generic)
            .bind(cat)
            .bind(pack)
            .bind(unit)
            .bind(mrp)
            .bind(sched)
            .bind(hlc)
            .bind(&dev)
            .execute(&mut *tx.tx)
            .await?;
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(
            &tx.sql("INSERT INTO batches (id, medicine_id, batch_no, expiry, on_hand, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 1, ?, ?)"),
        )
        .bind(clinicflow_domain::new_id())
        .bind(&id)
        .bind(batch)
        .bind(exp)
        .bind(stock)
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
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
                sex: Some(sex.into()),
                flags: flags.into_iter().map(String::from).collect(),
            },
        )
        .await?;
        pids.push(p.id);
    }
    let ch = |n: &str| visits::ChargeIn { service_id: svc[n].clone(), qty: 1 };
    let v1 = visits::check_in(
        &mut tx,
        &visits::CheckIn {
            patient_id: pids[0].clone(),
            doctor_id: docs[0].clone(),
            reason: "Sugar review".into(),
            pay_first: false,
            charges: vec![ch("Consultation")],
        },
    )
    .await?;
    visits::finish(
        &mut tx,
        &v1.id,
        &visits::Finish {
            charges: vec![ch("HbA1c"), ch("Lipid profile")],
            medicines: vec![
                visits::MedicineIn {
                    medicine_id: Some(med["Telmisartan 40 mg"].clone()),
                    written_as: "Telmisartan 40 mg".into(),
                    morning: 1,
                    noon: 0,
                    night: 0,
                    days: 30,
                    instructions: "After food".into(),
                },
                visits::MedicineIn {
                    medicine_id: Some(med["Metformin 500 mg"].clone()),
                    written_as: "Metformin 500 mg".into(),
                    morning: 1,
                    noon: 0,
                    night: 1,
                    days: 30,
                    instructions: "After food".into(),
                },
                visits::MedicineIn {
                    medicine_id: None,
                    written_as: "Dolo 650".into(),
                    morning: 1,
                    noon: 0,
                    night: 1,
                    days: 5,
                    instructions: "When fever".into(),
                },
            ],
        },
    )
    .await?;
    let v2 = visits::check_in(
        &mut tx,
        &visits::CheckIn { patient_id: pids[1].clone(), doctor_id: docs[0].clone(), reason: "BP".into(), pay_first: false, charges: vec![ch("Consultation")] },
    )
    .await?;
    visits::finish(&mut tx, &v2.id, &visits::Finish { charges: vec![ch("ECG")], medicines: vec![] }).await?;
    visits::check_in(
        &mut tx,
        &visits::CheckIn {
            patient_id: pids[2].clone(),
            doctor_id: docs[2].clone(),
            reason: "Booked online".into(),
            pay_first: true,
            charges: vec![ch("Consultation, specialist")],
        },
    )
    .await?;
    visits::check_in(
        &mut tx,
        &visits::CheckIn {
            patient_id: pids[3].clone(),
            doctor_id: docs[1].clone(),
            reason: "Stomach pain".into(),
            pay_first: false,
            charges: vec![ch("Ultrasound abdomen"), ch("Kidney function")],
        },
    )
    .await?;

    // An earlier bill still due for Abdul Salam (₹1,150).
    let lines = vec![super::billing::LineIn {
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
        doctor_id: None,
    }];
    let (bill, _, _) = super::billing::insert_bill(&mut tx, "lab", Some(&pids[1]), None, None, 0, &lines, "demo").await?;
    sqlx::query(&tx.sql("UPDATE bills SET visit_date = '2026-12-14' WHERE id = ?")).bind(&bill).execute(&mut *tx.tx).await?;
    tx.log("demo", "seed", "insert", &json!({"clinic": clinic})).await?;
    tx.commit().await?;
    Ok(true)
}
