//! The rest of today's FHIR types (port step 9g): the company's set-up, orders, samples, images, files, notes, consents
//! and who opened a record. Not published, because ClinicFlow 2 keeps no such records: Provenance. Staff tasks
//! stay inside the clinic: they are to-dos in free words, not orders.

use super::*;

pub(super) fn sql(kind: &str) -> Option<String> {
    Some(match kind {
        "HealthcareService" => {
            format!("SELECT id, {NONE} AS patient_id, {NONE} AS encounter_id, updated_at, clinic_id, code, name, status FROM departments WHERE deleted_at IS NULL")
        }
        // A doctor at a clinic; their weekly sessions there are the Schedule.
        "PractitionerRole" | "Schedule" => format!(
            "SELECT w.id, {NONE} AS patient_id, {NONE} AS encounter_id, w.updated_at, w.practitioner_id, d.name AS doctor, d.speciality, w.clinic_id, c.name AS clinic, \
             g.id AS department_id, g.name AS department, w.is_active FROM practitioner_clinics w JOIN practitioners d ON d.id = w.practitioner_id AND d.deleted_at IS NULL \
             JOIN clinics c ON c.id = w.clinic_id AND c.deleted_at IS NULL LEFT JOIN departments g ON g.id = w.department_id AND g.deleted_at IS NULL WHERE w.deleted_at IS NULL"
        ),
        "Medication" => format!(
            "SELECT id, {NONE} AS patient_id, {NONE} AS encounter_id, updated_at, code, name, generic_name, strength, form, is_active FROM medicines WHERE deleted_at IS NULL"
        ),
        "RelatedPerson" => format!(
            "SELECT r.id, r.patient_id, {NONE} AS encounter_id, r.updated_at, r.relationship, COALESCE(r.related_name, p.full_name) AS name, \
             COALESCE(r.related_phone_e164, p.phone_e164) AS phone FROM patient_relationships r LEFT JOIN patients p ON p.id = r.related_patient_id WHERE r.deleted_at IS NULL"
        ),
        "ServiceRequest" => format!(
            "SELECT i.id, o.patient_id, o.encounter_id, i.updated_at, 'lab' AS section, o.order_no AS number, t.code, i.display AS name, o.priority, \
                CASE WHEN o.status = 'cancelled' OR i.status = 'cancelled' THEN 'revoked' WHEN o.status = 'reported' THEN 'completed' ELSE 'active' END AS status, \
                o.clinical_notes AS note, o.created_at, o.requester_practitioner_id AS practitioner_id, d.name AS doctor, {NONE} AS to_id, {NONE} AS to_name \
                FROM lab_order_items i JOIN lab_orders o ON o.id = i.lab_order_id JOIN lab_tests t ON t.id = i.lab_test_id \
                LEFT JOIN practitioners d ON d.id = o.requester_practitioner_id WHERE o.status <> 'draft' AND i.deleted_at IS NULL AND o.deleted_at IS NULL \
             UNION ALL \
             SELECT e.id, o.patient_id, o.encounter_id, e.updated_at, 'scan', o.order_no, s.code, s.name, o.priority, \
                CASE WHEN o.status = 'cancelled' OR e.status = 'cancelled' THEN 'revoked' WHEN e.status = 'reported' THEN 'completed' ELSE 'active' END, \
                o.clinical_notes, o.created_at, o.practitioner_id, d.name, {NONE}, {NONE} \
                FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services s ON s.id = e.radiology_service_id \
                LEFT JOIN practitioners d ON d.id = o.practitioner_id WHERE e.deleted_at IS NULL AND o.deleted_at IS NULL \
             UNION ALL \
             SELECT r.id, r.patient_id, r.encounter_id, r.updated_at, 'referral', {NONE}, {NONE}, COALESCE(r.specialty, 'Referral'), r.urgency, \
                CASE r.status WHEN 'cancelled' THEN 'revoked' WHEN 'seen' THEN 'completed' ELSE 'active' END, \
                r.reason, r.created_at, r.from_practitioner_id, d.name, r.to_practitioner_id, COALESCE(t.name, r.to_external) \
                FROM referrals r LEFT JOIN practitioners d ON d.id = r.from_practitioner_id LEFT JOIN practitioners t ON t.id = r.to_practitioner_id WHERE r.deleted_at IS NULL"
        ),
        "MedicationDispense" => "SELECT x.id, x.patient_id, o.encounter_id, x.updated_at, x.clinic_id, c.name AS clinic, x.medicine_id, m.name AS medicine, m.strength, m.unit, \
             x.quantity, x.dispensed_at, b.batch_no FROM medication_dispenses x JOIN medicines m ON m.id = x.medicine_id JOIN clinics c ON c.id = x.clinic_id \
             LEFT JOIN stock_batches b ON b.id = x.batch_id LEFT JOIN pharmacy_order_items i ON i.id = x.pharmacy_order_item_id \
             LEFT JOIN pharmacy_orders o ON o.id = i.pharmacy_order_id WHERE x.deleted_at IS NULL"
            .into(),
        "Specimen" => "SELECT s.id, o.patient_id, o.encounter_id, s.updated_at, s.accession_no, s.specimen_type, s.container, s.collected_at, s.rejected_at, s.rejection_reason \
             FROM specimens s JOIN lab_orders o ON o.id = s.lab_order_id WHERE s.deleted_at IS NULL AND o.deleted_at IS NULL"
            .into(),
        // Only scans whose images are kept here.
        "ImagingStudy" => "SELECT e.id, o.patient_id, o.encounter_id, e.updated_at, e.accession_no, s.name, s.modality, COALESCE(e.started_at, e.done_at) AS started_at, \
             o.clinic_id, c.name AS clinic, i.images FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services s ON s.id = e.radiology_service_id \
             JOIN clinics c ON c.id = o.clinic_id JOIN (SELECT scan_exam_id, CAST(COUNT(*) AS BIGINT) AS images FROM scan_images WHERE deleted_at IS NULL GROUP BY scan_exam_id) i \
             ON i.scan_exam_id = e.id WHERE e.deleted_at IS NULL AND o.deleted_at IS NULL"
            .into(),
        "DocumentReference" => "SELECT p.id, p.patient_id, p.encounter_id, p.updated_at, p.category, p.title, p.document_date, p.created_at, d.mime, d.size, d.original_name \
             FROM patient_documents p JOIN documents d ON d.id = p.document_id AND d.deleted_at IS NULL WHERE p.deleted_at IS NULL"
            .into(),
        "Composition" => format!("SELECT {NOTE} FROM clinical_notes WHERE status = 'final' AND deleted_at IS NULL"),
        "Procedure" => "SELECT p.id, p.patient_id, p.encounter_id, p.updated_at, p.code, p.text, p.status, p.note, p.performed_at, u.name AS person FROM procedures p \
             LEFT JOIN users u ON u.id = p.performer_user_id WHERE p.deleted_at IS NULL"
            .into(),
        // Each answer is a row; the last one of its kind is the one that counts.
        "Consent" => format!(
            "SELECT n.id, n.patient_id, {NONE} AS encounter_id, n.updated_at, n.kind, n.granted, n.created_at, CASE WHEN EXISTS (SELECT 1 FROM patient_consents l \
             WHERE l.patient_id = n.patient_id AND l.kind = n.kind AND l.deleted_at IS NULL AND (l.created_at > n.created_at OR (l.created_at = n.created_at AND l.id > n.id))) \
             THEN 'inactive' ELSE 'active' END AS status FROM patient_consents n WHERE n.deleted_at IS NULL"
        ),
        "AuditEvent" => format!(
            "SELECT a.id, a.patient_id, {NONE} AS encounter_id, a.updated_at, a.action, a.detail, a.at, u.name AS person FROM patient_access_log a \
             LEFT JOIN users u ON u.id = a.user_id WHERE a.deleted_at IS NULL"
        ),
        _ => return None,
    })
}

/// A doctor's weekly sessions at a clinic, in words.
pub(super) async fn sessions(db: &Db, r: &R) -> Result<Value> {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let q = db.sql(
        "SELECT weekday, start_time, end_time FROM practitioner_schedules WHERE practitioner_id = ? AND clinic_id = ? AND is_active = 1 AND deleted_at IS NULL \
         ORDER BY weekday, start_time",
    );
    let rows: Vec<(i64, String, String)> = sqlx::query_as(&q).bind(r.t("practitioner_id")).bind(r.t("clinic_id")).fetch_all(db.pool()).await?;
    let day = |n: i64| usize::try_from(n - 1).ok().and_then(|n| DAYS.get(n)).copied().unwrap_or("");
    Ok(json!(rows.iter().map(|(d, a, b)| format!("{} {a} to {b}", day(*d))).collect::<Vec<_>>().join(", ")))
}

pub(super) fn map(org: &Org, kind: &str, r: &R, extra: Value) -> Value {
    let status = r.t("status").unwrap_or_default();
    let on = r.n("is_active") == Some(1);
    match kind {
        "HealthcareService" => json!({
            "identifier": [org.number("department", r.t("code"))], "active": status == "active", "providedBy": org.itself(),
            "location": [reference("Location", r.t("clinic_id").as_deref(), None)], "name": r.t("name"),
        }),
        "PractitionerRole" => json!({
            "active": on, "practitioner": r.link("Practitioner", "practitioner_id", "doctor"), "organization": org.itself(),
            "code": [concept(&hl7("practitioner-role"), Some("doctor"), Some("Doctor"), None)], "specialty": [{"text": r.t("speciality")}],
            "location": [r.link("Location", "clinic_id", "clinic")], "healthcareService": [r.link("HealthcareService", "department_id", "department")],
        }),
        "Schedule" => json!({
            "active": on, "serviceType": [{"text": r.t("speciality")}],
            "actor": [r.link("Practitioner", "practitioner_id", "doctor"), r.link("Location", "clinic_id", "clinic")], "comment": extra,
        }),
        "Medication" => json!({
            "identifier": [org.number("medicine", r.t("code"))], "code": {"text": both(r, "name", "strength")}, "status": if on { "active" } else { "inactive" },
            "form": {"text": r.t("form")}, "ingredient": r.t("generic_name").map(|g| json!([{"itemCodeableConcept": {"text": g}, "isActive": true}])),
        }),
        "RelatedPerson" => {
            let code = r.t("relationship").unwrap_or_default();
            let label = patient_record::relationship_label(&code);
            json!({
                "patient": r.patient(), "relationship": [if code == "O" { json!({"text": label}) } else { concept(&hl7("v3-RoleCode"), Some(&code), Some(label), None) }],
                "name": [{"text": r.t("name")}], "telecom": contact(r.t("phone"), None),
            })
        }
        "ServiceRequest" => {
            let (code, words) = match r.t("section").as_deref() {
                Some("lab") => ("108252007", "Laboratory procedure"),
                Some("scan") => ("363679005", "Imaging"),
                _ => ("3457005", "Patient referral"),
            };
            let to = r.t("to_id").map(|_| r.link("Practitioner", "to_id", "to_name")).unwrap_or_else(|| json!({"display": r.t("to_name")}));
            json!({
                "identifier": [org.number("order", r.t("number"))], "status": status, "intent": "order", "category": [concept(SNOMED, Some(code), Some(words), None)],
                "priority": if r.t("priority").as_deref() == Some("urgent") { "urgent" } else { "routine" },
                "code": concept(&org.system("service"), r.t("code").as_deref(), None, r.t("name").as_deref()),
                "subject": r.patient(), "encounter": r.visit(), "authoredOn": r.at("created_at"), "requester": r.link("Practitioner", "practitioner_id", "doctor"),
                "performer": [to], "note": [{"text": r.t("note")}],
            })
        }
        "MedicationDispense" => json!({
            "status": "completed", "medicationReference": reference("Medication", r.t("medicine_id").as_deref(), Some(&both(r, "medicine", "strength"))),
            "subject": r.patient(), "context": r.visit(), "location": r.link("Location", "clinic_id", "clinic"),
            "quantity": {"value": r.n("quantity"), "unit": r.t("unit")}, "whenHandedOver": r.at("dispensed_at"), "note": [{"text": r.t("batch_no").map(|b| format!("Batch {b}"))}],
        }),
        "Specimen" => json!({
            "accessionIdentifier": org.number("accession", r.t("accession_no")), "status": if r.n("rejected_at").is_some() { "unsatisfactory" } else { "available" },
            "type": {"text": r.t("specimen_type").map(|t| sentence(&t))}, "subject": r.patient(), "collection": {"collectedDateTime": r.at("collected_at")},
            "container": [{"description": r.t("container").map(|t| sentence(&t))}], "note": [{"text": r.t("rejection_reason")}],
        }),
        "ImagingStudy" => {
            let (code, words) = match r.t("modality").as_deref() {
                Some("xray") => ("DX", "Digital Radiography"),
                Some("ultrasound") => ("US", "Ultrasound"),
                Some("ct") => ("CT", "Computed Tomography"),
                Some("mri") => ("MR", "Magnetic Resonance"),
                Some("mammography") => ("MG", "Mammography"),
                _ => ("OT", "Other"),
            };
            json!({
                "identifier": [org.number("accession", r.t("accession_no"))], "status": "available", "modality": [{"system": DICOM, "code": code, "display": words}],
                "subject": r.patient(), "encounter": r.visit(), "started": r.at("started_at"), "basedOn": [reference("ServiceRequest", r.t("id").as_deref(), None)],
                "numberOfInstances": r.n("images"), "procedureCode": [{"text": r.t("name")}], "location": r.link("Location", "clinic_id", "clinic"),
            })
        }
        "DocumentReference" => {
            let category = r.t("category").unwrap_or_default();
            json!({
                "status": "current", "type": {"text": sentence(&category)}, "category": [concept(&org.system("document-category"), Some(&category), None, None)],
                "subject": r.patient(), "date": r.at("created_at"), "description": r.t("title"),
                // Relative to the address of this service; read with the same key.
                "content": [{"attachment": {"contentType": r.t("mime"), "url": r.t("id").map(|i| format!("Binary/{i}")), "size": r.n("size"), "title": r.t("original_name"),
                    "creation": r.t("document_date")}}],
                "context": {"encounter": [r.visit()]},
            })
        }
        "Procedure" => json!({
            "status": status, "code": concept(&org.system("procedure"), r.t("code").as_deref(), None, r.t("text").as_deref()), "subject": r.patient(), "encounter": r.visit(),
            "performedDateTime": r.at("performed_at"), "performer": r.t("person").map(|p| json!([{"actor": {"display": p}}])), "note": [{"text": r.t("note")}],
        }),
        "Consent" => {
            let granted = r.n("granted") == Some(1);
            let about = match r.t("kind").as_deref() {
                Some("visit_messages") => "Messages about visits".to_owned(),
                Some("offers") => "Offers and news".to_owned(),
                Some("record_sharing") => "Sharing the record".to_owned(),
                k => sentence(k.unwrap_or_default()),
            };
            json!({
                "status": status, "scope": concept(&hl7("consentscope"), Some("patient-privacy"), Some("Privacy Consent"), None),
                "category": [concept(LOINC, Some("59284-0"), Some("Patient Consent"), None), {"text": about}], "patient": r.patient(), "dateTime": r.at("created_at"),
                "organization": [org.itself()], "policyRule": {"text": "The patient's own choice"}, "provision": {"type": if granted { "permit" } else { "deny" }},
            })
        }
        "AuditEvent" => {
            let (action, words) = match r.t("action").as_deref() {
                Some("change" | "edit" | "merge") => ("U", "Changed"),
                Some("document") => ("E", "Document"),
                Some("fhir") => ("R", "Read by another system"),
                Some("portal") => ("R", "Patient portal"),
                Some("reason") => ("R", "Opened with a reason"),
                _ => ("R", "Opened"),
            };
            json!({
                "type": {"system": DICOM, "code": "110110", "display": "Patient Record"}, "subtype": [{"system": org.system("access"), "code": r.t("action"), "display": words}],
                "action": action, "recorded": r.at("at"), "outcome": "0",
                "agent": [{"who": {"display": r.t("person").unwrap_or_else(|| "ClinicFlow".into())}, "requestor": true}],
                "source": {"observer": {"display": "ClinicFlow"}, "type": [{"system": hl7("security-source-type"), "code": "4", "display": "Application Server"}]},
                "entity": [{"what": r.patient(), "type": {"system": hl7("audit-entity-type"), "code": "1", "display": "Person"}, "description": r.t("detail")}],
            })
        }
        _ => Value::Null,
    }
}

const DICOM: &str = "http://dicom.nema.org/resources/ontology/DCM";

fn both(r: &R, a: &str, b: &str) -> String {
    [r.t(a), r.t(b)].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// Where the file of a DocumentReference is kept: (disk, node, path, type). Its reading is logged.
pub async fn file(db: &Db, id: &str, who: &str) -> Result<(String, String, String, String)> {
    let q = db.sql(
        "SELECT p.patient_id, p.title, d.disk, d.node, d.path, d.mime FROM patient_documents p JOIN documents d ON d.id = p.document_id AND d.deleted_at IS NULL \
         WHERE p.id = ? AND p.deleted_at IS NULL",
    );
    let found: Option<(String, String, String, String, String, String)> = sqlx::query_as(&q).bind(id).fetch_optional(db.pool()).await?;
    let (patient, title, disk, node, path, mime) = found.ok_or(StoreError::NotFound)?;
    patient_record::log_access(db, &patient, None, "fhir", Some(&format!("The file {title} read by {who} (data sharing)"))).await?;
    Ok((disk, node, path, mime))
}

/// Most rows read at once for a bulk export.
const PAGE: i64 = 500;

/// Everything of one type, oldest id first, handed over page by page: `write` gets each page's resources. Returns the
/// count, and adds the patients to `seen`.
pub async fn export(
    db: &Db,
    org: &Org,
    kind: &str,
    patient: Option<&str>,
    since: Option<i64>,
    seen: &mut BTreeSet<String>,
    write: &mut (dyn FnMut(&[Value]) -> Result<()> + Send),
) -> Result<i64> {
    let mut s = Search { patient: patient.map(String::from), updated: since.map(|t| (">=", t)).into_iter().collect(), count: PAGE, ..Default::default() };
    s.after = Some(String::new());
    let mut n = 0;
    loop {
        let (found, patients) = fetch(db, org, kind, &s).await?;
        seen.extend(patients);
        n += found.resources.len() as i64;
        write(&found.resources)?;
        s.after = found.resources.last().and_then(|r| r["id"].as_str()).map(String::from);
        if (found.resources.len() as i64) < PAGE || s.after.is_none() {
            return Ok(n);
        }
    }
}

/// One line in each patient's "Who opened" for a bulk export.
pub async fn log_export(db: &Db, patients: &BTreeSet<String>, who: &str) -> Result<()> {
    let all: Vec<&String> = patients.iter().collect();
    for some in all.chunks(500) {
        let mut tx = db.begin().await?;
        for p in some {
            patient_record::log_in(&mut tx, p, None, "fhir", Some(&format!("Copied by {who} with many records (data sharing)"))).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
