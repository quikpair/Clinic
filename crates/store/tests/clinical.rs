//! Port step 5: nurse vitals and the doctor's consultation — impossible numbers refused, BMI, "Vitals done", the draft
//! note, diagnoses and problems, allergies with the medicine warning, Complete (final note, prescription, billing,
//! follow-up) and Amend keeping the old version. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::clinical::{self as cl, AllergyIn, Complete, ConditionIn, NoteIn, VitalsIn};
use clinicflow_store::repo::doctors::{self, ClinicFee, DoctorInput};
use clinicflow_store::repo::encounters::{self, CheckIn, MedicineIn};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::{admin, setup};
use std::collections::BTreeMap;

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-cl-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    let c = setup::Company {
        name: "Care Clinics".into(),
        code: "CCL".into(),
        clinic_name: "Main".into(),
        clinic_code: "MAIN".into(),
        owner_name: "Owner".into(),
        owner_email: "owner@care.test".into(),
        owner_password: "owner-pass-1".into(),
    };
    let owner = setup::company(&db, &c).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics").fetch_one(db.pool()).await.unwrap();
    (db, owner, main, dir)
}

fn vit(pairs: &[(&str, &str)], complaint: Option<&str>) -> VitalsIn {
    VitalsIn { values: pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<BTreeMap<_, _>>(), complaint: complaint.map(String::from) }
}

fn med(name: &str) -> MedicineIn {
    serde_json::from_value(serde_json::json!({"medicine_name": name, "morning": 1, "night": 1, "days": 3})).unwrap()
}

#[tokio::test]
async fn vitals_consultation_complete_and_amend() {
    let (db, owner, main, dir) = company().await;
    let all = admin::scope(&db, &owner).await.unwrap();
    let d = doctors::save_doctor(&db, &all, None, &DoctorInput { title: Some("Dr.".into()), name: "Anu Mathew".into(), ..Default::default() }).await.unwrap();
    doctors::save_clinic_fee(&db, &all, &d.id, &ClinicFee { clinic_id: main.clone(), consultation_fee: Some(30_000), ..Default::default() }).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(
        &mut tx,
        &NewPatient { name: "Fathima".into(), phone: Some("98950 11111".into()), age: Some(34), ..Default::default() },
        Some(&main),
        None,
    )
    .await
    .unwrap();
    let e = encounters::check_in(
        &mut tx,
        &CheckIn {
            patient_id: p.id.clone(),
            practitioner_id: d.id.clone(),
            clinic_id: Some(main.clone()),
            reason: String::new(),
            pay_first: false,
            charges: vec![],
            follow_up: false,
        },
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Vitals: impossible numbers and half a BP are refused; BMI is worked out; the visit is "Vitals done".
    assert!(cl::record_vitals(&db, &e.id, &vit(&[("bp_systolic", "1200"), ("bp_diastolic", "80")], None), None).await.is_err());
    assert!(cl::record_vitals(&db, &e.id, &vit(&[("bp_systolic", "120")], None), None).await.is_err());
    assert!(cl::record_vitals(&db, &e.id, &vit(&[("temperature", "98.65")], None), None).await.is_err());
    assert_eq!(cl::vitals_worklist(&db).await.unwrap()[0].vitals.len(), 0);
    let v = cl::record_vitals(
        &db,
        &e.id,
        &vit(&[("bp_systolic", "150"), ("bp_diastolic", "95"), ("temperature", "101.2"), ("weight", "62"), ("height", "158")], Some("Fever for 3 days")),
        None,
    )
    .await
    .unwrap();
    let code = |c: &str| v.iter().find(|o| o.code == c).unwrap().clone();
    assert_eq!((code("bmi").value.as_str(), code("bp_systolic").interpretation.as_deref()), ("24.8", Some("H")));
    assert_eq!(code("temperature").value, "101.2");
    assert_eq!(encounters::get(&db, &e.id).await.unwrap().status, "triaged");
    assert_eq!(cl::current_note(&db, &e.id).await.unwrap().unwrap().chief_complaint.as_deref(), Some("Fever for 3 days"));

    // The doctor's draft, diagnoses (first is the main one; long-term ones go to problems once), allergies.
    let draft = cl::save_draft(
        &db,
        &e.id,
        &NoteIn { chief_complaint: Some("Fever, body ache".into()), examination: Some("Throat congested".into()), ..Default::default() },
        None,
    )
    .await
    .unwrap();
    assert_eq!((draft.status.as_str(), draft.note_version), ("draft", 1));
    let dx = cl::add_diagnosis(&db, &e.id, &ConditionIn { text: "Viral fever".into(), code: Some("b34.9".into()), long_term: false }, None).await.unwrap();
    assert_eq!((dx.is_primary, dx.code.as_deref()), (1, Some("B34.9")));
    cl::add_diagnosis(&db, &e.id, &ConditionIn { text: "Hypertension".into(), code: None, long_term: true }, None).await.unwrap();
    assert_eq!(cl::problems_of(&db, &p.id).await.unwrap().len(), 1);
    cl::set_no_known_allergies(&db, &p.id, true).await.unwrap();
    cl::add_allergy(&db, &p.id, Some(&e.id), &AllergyIn { allergen: "Penicillin".into(), category: None, reaction: Some("Rash".into()), severe: false }, None)
        .await
        .unwrap();
    assert!(
        cl::add_allergy(&db, &p.id, None, &AllergyIn { allergen: "penicillin".into(), category: None, reaction: None, severe: false }, None).await.is_err()
    );
    assert!(cl::set_no_known_allergies(&db, &p.id, true).await.is_err(), "allergies are recorded");
    let c = cl::consultation(&db, &e.id).await.unwrap();
    assert!(!c.no_known_allergies);
    assert_eq!((c.diagnoses.len(), c.allergies.len(), c.vitals.len()), (2, 1, 6));

    // Complete: the allergy warning stops it until the doctor confirms.
    let mut done = Complete {
        note: NoteIn { chief_complaint: Some("Fever, body ache".into()), advice: Some("Fluids, rest".into()), ..Default::default() },
        medicines: vec![med("Paracetamol 650"), med("Penicillin V 250")],
        follow_up_days: Some(3),
        ..Default::default()
    };
    let err = cl::complete(&db, &e.id, &done, None).await.unwrap_err().to_string();
    assert!(err.contains("Penicillin"), "{err}");
    // A relative of penicillin, by its own name or inside a brand from the medicine list.
    let q = db.sql(
        "INSERT INTO medicines (id, code, name, generic_name, form, pack_size, unit, default_mrp, tax_rate, schedule, requires_prescription, storage, reorder_level, reorder_quantity, is_active, version, updated_at, updated_by_device) \
         VALUES ('brand', 'BR1', 'Novabrand 500', 'Amoxicillin 500 mg', 'capsule', 10, 'capsule', 1000, 1200, 'H', 1, 'room', 0, 0, 1, 1, 0, 'test')",
    );
    sqlx::query(&q).execute(db.pool()).await.unwrap();
    let picked = MedicineIn { medicine_id: Some("brand".into()), ..med("Novabrand 500") };
    for m in [med("Amoxicillin 500"), med("novabrand 500"), picked] {
        let one = Complete { medicines: vec![m.clone()], ..Default::default() };
        let err = cl::complete(&db, &e.id, &one, None).await.unwrap_err().to_string();
        assert!(err.contains("allergy: Penicillin"), "{}: {err}", m.medicine_name);
    }
    done.allergy_ok = true;
    let c = cl::complete(&db, &e.id, &done, None).await.unwrap();
    assert_eq!(c.encounter.status, "finished");
    let note = c.note.clone().unwrap();
    assert_eq!((note.status.as_str(), note.advice.as_deref()), ("final", Some("Fluids, rest")));
    assert_eq!(c.medicines.len(), 2);
    assert!(!c.letterhead.clinic.is_empty() && !c.letterhead.address.contains('{') && c.letterhead.doctor.is_some());
    assert_eq!(c.follow_up.as_ref().unwrap().status, "pending");
    assert!(cl::save_draft(&db, &e.id, &NoteIn::default(), None).await.is_err(), "final notes are amended, not edited");

    // Amend: a new final version with the reason; the old one stays as superseded.
    assert!(cl::amend(&db, &note.id, &NoteIn::default(), " ", None).await.is_err());
    let v2 = cl::amend(
        &db,
        &note.id,
        &NoteIn { chief_complaint: Some("Fever, body ache".into()), advice: Some("Fluids, rest, review if worse".into()), ..Default::default() },
        "Advice added",
        None,
    )
    .await
    .unwrap();
    assert_eq!((v2.note_version, v2.supersedes_id.as_deref()), (2, Some(note.id.as_str())));
    let versions = cl::note_versions(&db, &e.id).await.unwrap();
    assert_eq!(versions.iter().map(|n| n.status.as_str()).collect::<Vec<_>>(), vec!["final", "superseded"]);

    // The next visit shows this one as past, with its diagnoses and medicines as current.
    let mut tx = db.begin().await.unwrap();
    let e2 = encounters::check_in(
        &mut tx,
        &CheckIn {
            patient_id: p.id.clone(),
            practitioner_id: d.id.clone(),
            clinic_id: Some(main.clone()),
            reason: String::new(),
            pay_first: false,
            charges: vec![],
            follow_up: true,
        },
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let c2 = cl::consultation(&db, &e2.id).await.unwrap();
    assert_eq!(c2.past.len(), 1);
    assert_eq!(c2.past[0].diagnoses, vec!["Viral fever".to_string(), "Hypertension".to_string()]);
    assert_eq!(c2.current_medicines.len(), 2);
    assert!(c2.note.is_none() && c2.vitals.is_empty());

    let _ = std::fs::remove_dir_all(dir);
}
