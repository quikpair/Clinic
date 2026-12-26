//! Port step 9c: records as FHIR — every resource of the demo clinic is well formed (required fields, allowed codes,
//! nothing empty), every reference leads to something published, lab values appear only once reported, internal notes
//! never do, searches narrow, reading is logged, keys stop. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::repo::fhir::{self, Org, Search, TYPES};
use clinicflow_store::repo::{bookings, clinical, demo, lab, patient_record, radiology};
use clinicflow_store::{Db, StoreError};
use serde_json::Value;
use std::collections::HashSet;

fn required(kind: &str) -> &'static [&'static str] {
    match kind {
        "Appointment" => &["status", "participant", "start"],
        "Encounter" => &["status", "class", "subject"],
        "Condition" => &["subject", "code", "clinicalStatus", "category"],
        "Procedure" => &["status", "subject", "code"],
        "AllergyIntolerance" => &["patient", "code"],
        "Observation" => &["status", "code", "subject", "effectiveDateTime"],
        "MedicationRequest" => &["status", "intent", "medicationCodeableConcept", "subject"],
        "DiagnosticReport" => &["status", "code", "subject", "issued"],
        "Patient" => &["identifier", "name"],
        "PractitionerRole" => &["practitioner", "organization", "location"],
        "Schedule" => &["actor"],
        "Medication" => &["code", "status"],
        "RelatedPerson" => &["patient", "relationship", "name"],
        "ServiceRequest" => &["status", "intent", "subject", "code", "category"],
        "MedicationDispense" => &["status", "medicationReference", "subject", "quantity"],
        "Specimen" => &["status", "subject", "accessionIdentifier"],
        "ImagingStudy" => &["status", "subject", "numberOfInstances"],
        "DocumentReference" => &["status", "subject", "content"],
        "Composition" => &["status", "type", "subject", "date", "author", "title"],
        "Consent" => &["status", "scope", "category", "patient", "policyRule"],
        "AuditEvent" => &["type", "recorded", "agent", "source", "entity"],
        _ => &["name"],
    }
}

fn codes(kind: &str) -> &'static [&'static str] {
    match kind {
        "Appointment" => &["booked", "checked-in", "fulfilled", "noshow", "cancelled"],
        "Encounter" => &["planned", "arrived", "triaged", "in-progress", "finished", "cancelled"],
        "Observation" => &["registered", "preliminary", "final", "amended", "corrected", "cancelled", "entered-in-error"],
        "MedicationRequest" => &["active", "completed", "cancelled"],
        "DiagnosticReport" => &["final", "amended"],
        "Location" | "Medication" | "Consent" => &["active", "inactive"],
        "ServiceRequest" => &["active", "completed", "revoked"],
        "MedicationDispense" => &["completed"],
        "Specimen" => &["available", "unsatisfactory"],
        "ImagingStudy" => &["available"],
        "DocumentReference" => &["current"],
        "Composition" => &["final", "amended"],
        _ => &[],
    }
}

fn no_blanks(v: &Value, at: &str) {
    match v {
        Value::Null => panic!("null at {at}"),
        Value::String(s) => assert!(!s.trim().is_empty(), "empty text at {at}"),
        Value::Array(a) => {
            assert!(!a.is_empty(), "empty list at {at}");
            a.iter().enumerate().for_each(|(i, v)| no_blanks(v, &format!("{at}[{i}]")));
        }
        Value::Object(o) => {
            assert!(!o.is_empty(), "empty object at {at}");
            o.iter().for_each(|(k, v)| no_blanks(v, &format!("{at}.{k}")));
        }
        _ => {}
    }
}

fn references(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            if let Some(r) = o.get("reference").and_then(Value::as_str) {
                out.push(r.to_owned());
            }
            o.values().for_each(|v| references(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| references(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn records_are_well_formed() {
    let dir = std::env::temp_dir().join(format!("cf-fhir-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    let org = Org { slug: "demo".into(), name: "Al Shifa".into() };

    // A lab order: nothing of it is published until its report is given.
    let me: String = sqlx::query_scalar("SELECT patient_id FROM prescriptions ORDER BY id LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let test = lab::catalog(&db).await.unwrap().into_iter().find(|t| t.code == "HBA1C").unwrap().id;
    let new: lab::NewOrder = serde_json::from_value(serde_json::json!({"patient_id": me, "tests": [test]})).unwrap();
    let mut tx = db.begin().await.unwrap();
    let order = lab::register(&mut tx, &new, "u1", &main, true, 0).await.unwrap().order_id;
    tx.commit().await.unwrap();
    lab::collect(&db, &order, Some("u1")).await.unwrap();
    let row = lab::order(&db, &order).await.unwrap().rows.remove(0);
    lab::save_results(&db, &order, &[lab::ResultIn { item_id: row.item_id, test_id: row.test_id, value: "7.9".into(), comment: None }], Some("u1"))
        .await
        .unwrap();
    lab::verify(&db, &order, "u2").await.unwrap();
    let mine = |kind: &'static str| {
        let (db, org, me) = (db.clone(), org.clone(), me.clone());
        async move { fhir::search(&db, &org, kind, &Search { patient: Some(me), count: 100, ..Default::default() }, "Test").await.unwrap() }
    };
    let before = mine("Observation").await;
    assert!(!before.resources.iter().any(|o| o["code"]["text"] == "HbA1c"), "not before the report is given");
    let reports = mine("DiagnosticReport").await.total;
    lab::release(&db, &order, Some("Raised"), Some("u2")).await.unwrap();
    let hba1c = mine("Observation").await.resources.into_iter().find(|o| o["code"]["text"] == "HbA1c").expect("published now");
    assert_eq!(hba1c["valueQuantity"]["value"], serde_json::json!(7.9));
    assert_eq!(hba1c["interpretation"][0]["coding"][0]["code"], "H");
    assert_eq!(mine("DiagnosticReport").await.total, reports + 1);

    // One of each kind the demo may lack: a booking, an allergy, a diagnosis, a signed scan.
    let doctor: String = sqlx::query_scalar("SELECT practitioner_id FROM practitioner_clinics WHERE is_active = 1 ORDER BY practitioner_id LIMIT 1")
        .fetch_one(db.pool())
        .await
        .unwrap();
    let mut booked = false;
    for n in 1..8 {
        let date = clinicflow_domain::booking::add_days(&clinicflow_store::today(), n).unwrap();
        let day = bookings::availability(&db, &doctor, &main, &date).await.unwrap();
        let time = day.slots.iter().find(|s| s.free).map(|s| s.time.clone());
        let session = day.tokens.iter().find(|t| t.open).map(|t| t.start.clone());
        if time.is_some() || session.is_some() {
            let session = if time.is_some() { None } else { session };
            let b = bookings::BookInput {
                patient_id: me.clone(),
                practitioner_id: doctor.clone(),
                clinic_id: main.clone(),
                date,
                time,
                session,
                ..Default::default()
            };
            bookings::book(&db, &b, None).await.unwrap();
            booked = true;
            break;
        }
    }
    assert!(booked, "a demo doctor has a free time this week");
    let allergy =
        serde_json::from_value(serde_json::json!({"allergen": "Penicillin", "category": "medication", "reaction": "Rash", "criticality": "high"})).unwrap();
    clinical::add_allergy(&db, &me, None, &allergy, None).await.unwrap();
    let visit: String = sqlx::query_scalar(&db.sql("SELECT id FROM encounters WHERE patient_id = ? LIMIT 1")).bind(&me).fetch_one(db.pool()).await.unwrap();
    let diagnosis = serde_json::from_value(serde_json::json!({"code": "E11.9", "text": "Type 2 diabetes"})).unwrap();
    clinical::add_diagnosis(&db, &visit, &diagnosis, None).await.unwrap();
    let dressing = clinical::ProcedureIn { text: "Wound dressing".into(), code: None, note: Some("Left foot".into()) };
    clinical::add_procedure(&db, &visit, &dressing, None).await.unwrap();
    let scan = radiology::catalog(&db).await.unwrap().remove(0).id;
    let new: radiology::NewScanOrder = serde_json::from_value(serde_json::json!({"patient_id": me, "scans": [scan]})).unwrap();
    let mut tx = db.begin().await.unwrap();
    radiology::register(&mut tx, &new, "u1", &main, true, 0).await.unwrap();
    tx.commit().await.unwrap();
    let exam = radiology::of_patient(&db, &me, 1).await.unwrap().remove(0).exam_id;
    radiology::start(&db, &exam, "u1").await.unwrap();
    radiology::done(&db, &exam, None, "u1").await.unwrap();
    let words: radiology::ReportIn = serde_json::from_value(serde_json::json!({"findings": "Clear", "impression": "Normal study", "advice": ""})).unwrap();
    let scans = mine("DiagnosticReport").await.total;
    radiology::sign(&db, &exam, &words, "u2").await.unwrap();
    let r = mine("DiagnosticReport").await;
    assert_eq!(r.total, scans + 1, "a scan report only once signed");
    assert!(r.resources.iter().any(|r| r["conclusion"] == "Normal study" && r["category"][0]["coding"][0]["code"] == "RAD"));
    let c = mine("Condition").await.resources.into_iter().find(|c| c["code"]["text"] == "Type 2 diabetes").unwrap();
    assert_eq!(c["code"]["coding"][0]["code"], "E11.9");

    // ClinicFlow's own marker on a patient, an old number, and a patient without a name.
    let mut tx = db.begin().await.unwrap();
    clinicflow_store::repo::patients::add_identifier(&mut tx, &me, "not_duplicate_of", "someone").await.unwrap();
    clinicflow_store::repo::patients::add_identifier(&mut tx, &me, "local_legacy", "OP-77").await.unwrap();
    tx.commit().await.unwrap();
    let p = fhir::read(&db, &org, "Patient", &me, "Test").await.unwrap();
    let numbers = p["identifier"].to_string();
    assert!(numbers.contains("OP-77") && !numbers.contains("someone"), "{numbers}");

    // What the demo lacks: a department, a mother, consents, a file that is also a scan image, medicine given, a note.
    let put = async |sql: &str, values: &[&str]| {
        let sql = db.sql(sql);
        let mut q = sqlx::query(&sql);
        for v in values {
            q = q.bind(*v);
        }
        q.execute(db.pool()).await.unwrap();
    };
    put("INSERT INTO departments (id, clinic_id, code, name, status, version, updated_at, updated_by_device) VALUES ('dep-1', ?, 'GEN', 'General', 'active', 1, 0, 't')", &[&main]).await;
    put("UPDATE practitioner_clinics SET department_id = 'dep-1' WHERE practitioner_id = ?", &[&doctor]).await;
    put(
        "INSERT INTO patient_relationships (id, patient_id, related_name, relationship, shares_phone, is_emergency_contact, version, updated_at, updated_by_device) \
         VALUES ('rel-1', ?, 'Amina', 'MTH', 0, 1, 1, 0, 't')",
        &[&me],
    )
    .await;
    for (id, granted, at) in [("con-1", 1, 1), ("con-2", 0, 2)] {
        let sql = format!(
            "INSERT INTO patient_consents (id, patient_id, kind, granted, created_at, version, updated_at, updated_by_device) VALUES ('{id}', ?, 'offers', {granted}, {at}, 1, 0, 't')"
        );
        put(&sql, &[&me]).await;
    }
    let info = patient_record::DocumentInfo { category: "scan_image".into(), title: "Chest".into(), document_date: None };
    let stored = patient_record::StoredFile {
        id: clinicflow_domain::new_id(),
        disk: "local".into(),
        node: "test".into(),
        path: "demo/a.jpg".into(),
        original_name: "a.jpg".into(),
        mime: "image/jpeg".into(),
        size: 3,
        checksum: "00".into(),
    };
    let file = patient_record::add_document(&db, &me, &info, &stored, None, None).await.unwrap().id;
    put(
        "INSERT INTO scan_images (id, scan_exam_id, patient_document_id, created_at, version, updated_at, updated_by_device) VALUES ('img-1', ?, ?, 0, 1, 0, 't')",
        &[&exam, &file],
    )
    .await;
    put(
        "INSERT INTO medication_dispenses (id, clinic_id, patient_id, medicine_id, batch_id, quantity, unit_price, dispensed_at, version, updated_at, updated_by_device) \
         SELECT 'dis-1', ?, ?, medicine_id, id, 10, 100, 1, 1, 0, 't' FROM stock_batches ORDER BY id LIMIT 1",
        &[&main, &me],
    )
    .await;
    put(
        "INSERT INTO clinical_notes (id, clinic_id, patient_id, encounter_id, practitioner_id, chief_complaint, status, note_version, finalized_at, created_at, version, updated_at, \
         updated_by_device) VALUES ('note-1', ?, ?, ?, ?, 'Fever', 'final', 2, 1, 1, 1, 0, 't')",
        &[&main, &me, &visit, &doctor],
    )
    .await;
    let consents = mine("Consent").await.resources;
    let state = |id: &str| consents.iter().find(|c| c["id"] == id).map(|c| (c["status"].clone(), c["provision"]["type"].clone())).unwrap();
    assert_eq!(state("con-1"), ("inactive".into(), "permit".into()));
    assert_eq!(state("con-2"), ("active".into(), "deny".into()));
    let orders = mine("ServiceRequest").await.resources;
    assert!(orders.iter().any(|o| o["id"] == exam.as_str() && o["status"] == "completed"), "the reported scan");
    let note = fhir::read(&db, &org, "Composition", "note-1", "Test").await.unwrap();
    assert_eq!(note["status"], "amended");
    assert!(note["section"].to_string().contains("Condition/"), "{note}");
    let role = fhir::search(&db, &org, "PractitionerRole", &Search { count: 100, ..Default::default() }, "Test").await.unwrap();
    assert!(role.resources.iter().any(|r| r["healthcareService"][0]["reference"] == "HealthcareService/dep-1"));

    // Everything the demo clinic has.
    let mut ids = HashSet::new();
    let mut links = vec![];
    for kind in TYPES {
        let f = fhir::search(&db, &org, kind, &Search { count: 10_000, ..Default::default() }, "Test").await.unwrap();
        assert_eq!(f.total as usize, f.resources.len(), "{kind}");
        assert!(f.total > 0, "the demo has no {kind}");
        for r in &f.resources {
            let id = r["id"].as_str().unwrap();
            assert!(!id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'), "{kind} id {id}");
            assert_eq!(r["resourceType"], kind);
            no_blanks(r, kind);
            for f in required(kind) {
                assert!(!r[*f].is_null(), "{kind}/{id} has no {f}");
            }
            if !codes(kind).is_empty() {
                assert!(codes(kind).contains(&r["status"].as_str().unwrap()), "{kind} status {}", r["status"]);
            }
            assert!(ids.insert(format!("{kind}/{id}")), "twice: {kind}/{id}");
            references(r, &mut links);
        }
    }
    for l in links {
        assert!(ids.contains(&l), "{l} leads nowhere");
    }

    // The whole record of one patient stands on its own.
    let all = fhir::everything(&db, &org, &me, "City Hospital").await.unwrap();
    let have: HashSet<String> = all.iter().map(|r| format!("{}/{}", r["resourceType"].as_str().unwrap(), r["id"].as_str().unwrap())).collect();
    let mut links = vec![];
    all.iter().for_each(|r| references(r, &mut links));
    for l in links {
        assert!(have.contains(&l), "{l} is not in the whole record");
        assert!(!l.starts_with("Patient/") || l == format!("Patient/{me}"), "someone else's record");
    }
    let log = patient_record::access_log(&db, &me).await.unwrap();
    assert!(log.iter().any(|a| a.action == "fhir" && a.detail.as_deref().is_some_and(|d| d.contains("City Hospital"))));

    // In bulk: the same records as page by page, one line for each patient's list.
    for kind in ["Patient", "Observation", "Medication", "Composition"] {
        let all = fhir::search(&db, &org, kind, &Search { count: 10_000, ..Default::default() }, "Test").await.unwrap();
        let (mut seen, mut got) = (std::collections::BTreeSet::new(), HashSet::new());
        let mut write = |page: &[Value]| {
            got.extend(page.iter().map(|r| r["id"].to_string()));
            Ok(())
        };
        assert_eq!(fhir::export(&db, &org, kind, None, None, &mut seen, &mut write).await.unwrap(), all.total, "{kind}");
        assert_eq!(got, all.resources.iter().map(|r| r["id"].to_string()).collect());
        assert_eq!(seen.is_empty(), kind == "Medication");
        let later = Some(clinicflow_store::now_ms() + 60_000);
        assert_eq!(fhir::export(&db, &org, kind, Some(&me), later, &mut seen, &mut |_| Ok(())).await.unwrap(), 0);
    }

    // Paging and filters.
    let all = fhir::search(&db, &org, "Patient", &Search { count: 100, ..Default::default() }, "Test").await.unwrap();
    let page = fhir::search(&db, &org, "Patient", &Search { count: 1, offset: 1, ..Default::default() }, "Test").await.unwrap();
    assert_eq!((page.total, page.resources.len(), &page.resources[0]), (all.total, 1, &all.resources[1]));
    let now = clinicflow_store::now_ms();
    let from = |op: &'static str, ms: i64| Search { updated: vec![(op, ms)], count: 100, ..Default::default() };
    assert_eq!(fhir::search(&db, &org, "Encounter", &from(">=", now + 60_000), "Test").await.unwrap().total, 0);
    assert!(fhir::search(&db, &org, "Encounter", &from("<=", now + 60_000), "Test").await.unwrap().total > 0);
    assert!(matches!(fhir::read(&db, &org, "Patient", "nobody", "Test").await, Err(StoreError::NotFound)));
    assert!(matches!(fhir::everything(&db, &org, "nobody", "Test").await, Err(StoreError::NotFound)));
    assert!(fhir::search(&db, &org, "Invoice", &Search::default(), "Test").await.is_err());

    // Keys.
    assert!(fhir::add_key(&db, " ", "s", "u1").await.is_err());
    fhir::add_key(&db, "City Hospital", "secret-1", "u1").await.unwrap();
    assert_eq!(fhir::use_key(&db, "secret-1").await.unwrap(), "City Hospital");
    assert!(fhir::use_key(&db, "secret-2").await.is_err());
    let k = fhir::keys(&db).await.unwrap().remove(0);
    assert!(k.last_used_at.is_some());
    fhir::remove_key(&db, &k.id).await.unwrap();
    assert!(fhir::use_key(&db, "secret-1").await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}
