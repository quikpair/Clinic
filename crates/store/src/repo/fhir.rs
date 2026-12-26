//! Records as FHIR R4 for other systems (today's docs/fhir.md, port step 9c), read-only. Each type is one query with the
//! same four leading columns (id, patient_id, encounter_id, updated_at) and one mapping. Drafts, unverified lab values
//! and replaced report versions are never published, nor ClinicFlow's own markers on a patient.

use super::patient_record;
use crate::{Db, Result, StoreError, now_ms};
use clinicflow_domain::fhir::{ICD10, LOINC, SNOMED, UCUM, clean, concept, decimal, instant, local, reference};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use sqlx::any::AnyRow;
use std::collections::BTreeSet;
use std::pin::Pin;

mod more;
pub use more::{export, file, log_export};

/// The company, as FHIR's Organization (its account name is its id).
#[derive(Debug, Clone)]
pub struct Org {
    pub slug: String,
    pub name: String,
}

impl Org {
    fn system(&self, what: &str) -> String {
        format!("urn:clinicflow:{}:{what}", self.slug)
    }
    fn number(&self, what: &str, value: Option<String>) -> Value {
        value.map(|v| json!({"system": self.system(what), "value": v})).unwrap_or(Value::Null)
    }
    fn itself(&self) -> Value {
        reference("Organization", Some(&self.slug), None)
    }
}

/// Published types. Those from [`PATIENT`] on belong to a patient.
pub const TYPES: [&str; 25] = [
    "Organization",
    "Location",
    "Practitioner",
    "HealthcareService",
    "PractitionerRole",
    "Schedule",
    "Medication",
    "Patient",
    "Appointment",
    "Encounter",
    "Condition",
    "AllergyIntolerance",
    "Observation",
    "MedicationRequest",
    "DiagnosticReport",
    "RelatedPerson",
    "ServiceRequest",
    "MedicationDispense",
    "Specimen",
    "ImagingStudy",
    "DocumentReference",
    "Composition",
    "Procedure",
    "Consent",
    "AuditEvent",
];

const PATIENT: usize = 7;

pub fn of_patient(kind: &str) -> bool {
    TYPES[PATIENT..].contains(&kind)
}

/// The columns of a signed note.
const NOTE: &str =
    "id, patient_id, encounter_id, practitioner_id, chief_complaint, history, examination, assessment, plan, advice, note_version, finalized_at, updated_at";

const NONE: &str = "CAST(NULL AS TEXT)";

fn sql(kind: &str) -> Option<String> {
    Some(match kind {
        "Location" => format!("SELECT id, {NONE} AS patient_id, {NONE} AS encounter_id, updated_at, code, name, address, phone_e164, email, status FROM clinics WHERE deleted_at IS NULL"),
        "Practitioner" => format!(
            "SELECT id, {NONE} AS patient_id, {NONE} AS encounter_id, updated_at, title, name, qualification, registration_no, registration_council, gender, phone, email, status \
             FROM practitioners WHERE deleted_at IS NULL"
        ),
        "Patient" => format!(
            "SELECT id, id AS patient_id, {NONE} AS encounter_id, updated_at, mrn, full_name, given_name, family_name, gender, birth_date, phone_e164, email, address, \
             preferred_language, status, merged_into_id FROM patients WHERE deleted_at IS NULL"
        ),
        "Appointment" => "SELECT a.id, a.patient_id, a.encounter_id, a.updated_at, a.appointment_no, a.status, a.visit_type, a.starts_at, a.ends_at, a.notes, a.cancellation_reason, \
             a.created_at, a.practitioner_id, d.name AS doctor, d.speciality, a.clinic_id, c.name AS clinic FROM appointments a JOIN practitioners d ON d.id = a.practitioner_id \
             JOIN clinics c ON c.id = a.clinic_id WHERE a.deleted_at IS NULL"
            .into(),
        "Encounter" => "SELECT e.id, e.patient_id, e.id AS encounter_id, e.updated_at, e.encounter_no, e.status, e.type, e.priority, e.appointment_id, e.arrived_at, e.started_at, \
             e.ended_at, e.created_at, e.practitioner_id, d.name AS doctor, e.clinic_id, c.name AS clinic FROM encounters e LEFT JOIN practitioners d ON d.id = e.practitioner_id \
             JOIN clinics c ON c.id = e.clinic_id WHERE e.deleted_at IS NULL"
            .into(),
        "Condition" => "SELECT id, patient_id, encounter_id, updated_at, code, code_system, text, category, clinical_status, created_at FROM conditions WHERE deleted_at IS NULL".into(),
        "AllergyIntolerance" => {
            "SELECT id, patient_id, encounter_id, updated_at, allergen, category, reaction, criticality, clinical_status, created_at FROM allergies WHERE deleted_at IS NULL".into()
        }
        // Vital signs, and the verified values of lab orders whose report was given.
        "Observation" => format!(
            "SELECT id, patient_id, encounter_id, updated_at, category, code, loinc, value_tenths AS value, CAST(10 AS BIGINT) AS per, {NONE} AS words, unit, interpretation, \
                CAST(NULL AS BIGINT) AS low, CAST(NULL AS BIGINT) AS high, {NONE} AS usual, status, effective_at FROM observations WHERE deleted_at IS NULL \
             UNION ALL \
             SELECT r.id, o.patient_id, o.encounter_id, r.updated_at, 'laboratory', t.name, t.loinc, r.value_milli, CAST(1000 AS BIGINT), r.value_text, r.unit, r.flag, \
                r.ref_low, r.ref_high, r.ref_text, 'final', COALESCE(r.verified_at, r.entered_at) FROM lab_results r JOIN lab_orders o ON o.id = r.lab_order_id \
                JOIN lab_tests t ON t.id = r.lab_test_id WHERE r.status = 'verified' AND o.status = 'reported' AND r.deleted_at IS NULL AND o.deleted_at IS NULL"
        ),
        "MedicationRequest" => "SELECT i.id, r.patient_id, r.encounter_id, i.updated_at, r.prescription_no, i.sort, r.status, i.medicine_name, i.strength, i.form, i.route, i.dose_quantity, \
             i.dose_unit, i.frequency, i.timing, i.duration_days, i.quantity, i.instructions, r.issued_at, r.practitioner_id, d.name AS doctor FROM prescription_items i \
             JOIN prescriptions r ON r.id = i.prescription_id LEFT JOIN practitioners d ON d.id = r.practitioner_id \
             WHERE r.issued_at IS NOT NULL AND r.deleted_at IS NULL AND i.deleted_at IS NULL"
            .into(),
        "DiagnosticReport" => format!(
            "SELECT p.id, p.patient_id, o.encounter_id, p.updated_at, 'LAB' AS section, o.id AS source_id, o.order_no AS number, 'Laboratory report' AS title, p.status, \
                p.conclusion, {NONE} AS findings, {NONE} AS advice, o.created_at AS taken_at, p.released_at AS issued_at FROM lab_reports p JOIN lab_orders o ON o.id = p.lab_order_id \
                WHERE p.status IN ('final', 'amended') AND p.deleted_at IS NULL \
                AND p.report_version = (SELECT MAX(v.report_version) FROM lab_reports v WHERE v.lab_order_id = p.lab_order_id AND v.deleted_at IS NULL) \
             UNION ALL \
             SELECT p.id, o.patient_id, o.encounter_id, p.updated_at, 'RAD', e.id, e.accession_no, s.name, p.status, p.impression, p.findings, p.advice, e.done_at, p.signed_at \
                FROM scan_reports p JOIN scan_exams e ON e.id = p.scan_exam_id JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services s ON s.id = e.radiology_service_id \
                WHERE p.status IN ('final', 'amended') AND p.superseded_by_id IS NULL AND p.deleted_at IS NULL"
        ),
        k => return more::sql(k),
    })
}

struct R(AnyRow);

impl R {
    fn t(&self, c: &str) -> Option<String> {
        self.0.try_get::<Option<String>, _>(c).ok().flatten().filter(|s| !s.trim().is_empty())
    }
    fn n(&self, c: &str) -> Option<i64> {
        self.0.try_get::<Option<i64>, _>(c).ok().flatten()
    }
    fn at(&self, c: &str) -> Option<String> {
        self.n(c).map(instant)
    }
    fn link(&self, kind: &str, id: &str, name: &str) -> Value {
        reference(kind, self.t(id).as_deref(), self.t(name).as_deref())
    }
    fn patient(&self) -> Value {
        reference("Patient", self.t("patient_id").as_deref(), None)
    }
    fn visit(&self) -> Value {
        reference("Encounter", self.t("encounter_id").as_deref(), None)
    }
}

fn hl7(name: &str) -> String {
    format!("http://terminology.hl7.org/CodeSystem/{name}")
}

fn contact(phone: Option<String>, email: Option<String>) -> Value {
    json!([phone.map(|p| json!({"system": "phone", "value": p})), email.map(|e| json!({"system": "email", "value": e}))])
}

/// Addresses are JSON parts; an older plain text is given as it is.
fn address(a: Option<String>) -> Value {
    let Some(a) = a else { return Value::Null };
    match serde_json::from_str::<Value>(&a) {
        Ok(v) if v.is_object() => {
            json!([{"line": [v["line1"]], "city": v["city"], "district": v["district"], "postalCode": v["postal_code"], "country": "IN"}])
        }
        _ => json!([{"text": a}]),
    }
}

fn one_of(v: Option<String>, allowed: &[&str]) -> Option<String> {
    v.filter(|v| allowed.contains(&v.as_str()))
}

fn sentence(s: &str) -> String {
    let s = s.replace(['_', '-'], " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The parts of a resource that need another query.
async fn extra(db: &Db, org: &Org, kind: &str, r: &R) -> Result<Value> {
    let id = r.t("id").unwrap_or_default();
    match kind {
        "Patient" => {
            let rows: Vec<(String, String)> =
                sqlx::query_as(&db.sql("SELECT system, value FROM patient_identifiers WHERE patient_id = ? AND deleted_at IS NULL ORDER BY system"))
                    .bind(&id)
                    .fetch_all(db.pool())
                    .await?;
            Ok(rows
                .into_iter()
                .filter_map(|(system, value)| {
                    let system = match system.as_str() {
                        "local_legacy" => org.system("old-number"),
                        "abha_number" => "https://healthid.ndhm.gov.in".into(),
                        "abha_address" => "https://healthid.abdm.gov.in".into(),
                        // The MRN is given first; anything else is ClinicFlow's own note.
                        _ => return None,
                    };
                    Some(json!({"system": system, "value": value}))
                })
                .collect())
        }
        "DiagnosticReport" if r.t("section").as_deref() == Some("LAB") => {
            let q = db.sql(
                "SELECT r.id FROM lab_results r JOIN lab_orders o ON o.id = r.lab_order_id WHERE r.lab_order_id = ? AND r.status = 'verified' AND o.status = 'reported' \
                 AND r.deleted_at IS NULL ORDER BY r.id",
            );
            let ids: Vec<String> = sqlx::query_scalar(&q).bind(r.t("source_id")).fetch_all(db.pool()).await?;
            Ok(ids.iter().map(|i| reference("Observation", Some(i), None)).collect())
        }
        "Schedule" => more::sessions(db, r).await,
        "Composition" => Ok(compose(db, org, r).await?.0),
        _ => Ok(Value::Null),
    }
}

fn map(org: &Org, kind: &str, r: &R, extra: Value) -> Value {
    if kind == "Composition" {
        return extra;
    }
    let status = r.t("status").unwrap_or_default();
    let mut v = match kind {
        "Location" => json!({
            "identifier": [org.number("clinic", r.t("code"))], "status": if status == "active" { "active" } else { "inactive" }, "name": r.t("name"), "mode": "instance",
            "type": [concept(&hl7("v3-RoleCode"), Some("OF"), Some("Outpatient facility"), Some("Clinic"))],
            "telecom": contact(r.t("phone_e164"), r.t("email")), "address": address(r.t("address")).get(0), "managingOrganization": org.itself(),
        }),
        "Practitioner" => {
            let council =
                r.t("registration_council").map(|c| format!(":{}", c.to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "-"))).unwrap_or_default();
            json!({
                "identifier": [r.t("registration_no").map(|n| json!({
                    "type": concept(&hl7("v2-0203"), Some("MD"), Some("Medical License number"), None), "system": org.system(&format!("registration{council}")), "value": n,
                }))],
                "active": status == "active", "name": [{"text": r.t("name"), "prefix": [r.t("title")]}], "telecom": contact(r.t("phone"), r.t("email")),
                "gender": one_of(r.t("gender"), &["male", "female", "other", "unknown"]), "qualification": [{"code": {"text": r.t("qualification")}}],
            })
        }
        "Patient" => {
            let mut numbers = vec![json!({"use": "official", "system": org.system("mrn"), "value": r.t("mrn")})];
            numbers.extend(extra.as_array().cloned().unwrap_or_default());
            json!({
                "identifier": numbers, "active": status == "active",
                "name": [r.t("full_name").map(|n| json!({"use": "official", "text": n, "family": r.t("family_name"), "given": [r.t("given_name")]}))],
                "telecom": contact(r.t("phone_e164"), r.t("email")), "gender": r.t("gender"), "birthDate": r.t("birth_date"), "address": address(r.t("address")),
                "communication": [{"language": concept("urn:ietf:bcp:47", r.t("preferred_language").as_deref(), None, None)}], "managingOrganization": org.itself(),
                "link": r.t("merged_into_id").map(|m| json!([{"other": reference("Patient", Some(&m), None), "type": "replaced-by"}])),
            })
        }
        "Appointment" => {
            let state = match status.as_str() {
                "checked_in" => "checked-in",
                "completed" => "fulfilled",
                "no_show" => "noshow",
                "cancelled" | "rescheduled" => "cancelled",
                _ => "booked",
            };
            let accepted = |actor: Value| json!({"actor": actor, "status": "accepted"});
            json!({
                "identifier": [org.number("appointment", r.t("appointment_no"))], "status": state,
                "cancelationReason": if state == "cancelled" { json!({"text": r.t("cancellation_reason")}) } else { Value::Null },
                "appointmentType": concept(&hl7("v2-0276"), Some(if r.t("visit_type").as_deref() == Some("follow_up") { "FOLLOWUP" } else { "ROUTINE" }), None, None),
                "serviceType": [{"text": r.t("speciality")}], "start": r.t("starts_at").and_then(|t| local(&t)), "end": r.t("ends_at").and_then(|t| local(&t)),
                "created": r.at("created_at"), "comment": r.t("notes"),
                "participant": [accepted(r.patient()), accepted(r.link("Practitioner", "practitioner_id", "doctor")), accepted(r.link("Location", "clinic_id", "clinic"))],
            })
        }
        "Encounter" => {
            let emergency = r.t("type").as_deref() == Some("emergency");
            let (code, words) = if emergency { ("EMER", "emergency") } else { ("AMB", "ambulatory") };
            json!({
                "identifier": [org.number("encounter", r.t("encounter_no"))], "status": status.replace('_', "-"),
                "class": {"system": hl7("v3-ActCode"), "code": code, "display": words}, "type": [{"text": r.t("type").map(|t| sentence(&t))}],
                "priority": concept(&hl7("v3-ActPriority"), Some(match r.t("priority").as_deref() { Some("emergency") => "EM", Some("priority" | "urgent") => "UR", _ => "R" }), None, None),
                "subject": r.patient(),
                "participant": r.t("practitioner_id").map(|_| json!([{
                    "type": [concept(&hl7("v3-ParticipationType"), Some("ATND"), Some("attender"), None)], "individual": r.link("Practitioner", "practitioner_id", "doctor"),
                }])),
                "appointment": [reference("Appointment", r.t("appointment_id").as_deref(), None)],
                "period": {"start": r.at("arrived_at").or_else(|| r.at("created_at")), "end": r.at("ended_at")},
                "location": [{"location": r.link("Location", "clinic_id", "clinic")}], "serviceProvider": org.itself(),
            })
        }
        "Condition" => {
            let system = match r.t("code_system").unwrap_or_default().to_uppercase().as_str() {
                "ICD-10" | "ICD10" => ICD10.to_owned(),
                "SNOMED" | "SNOMED-CT" | "SCT" => SNOMED.to_owned(),
                _ => org.system("condition"),
            };
            let (cat, cat_words) = if r.t("category").as_deref() == Some("problem-list-item") {
                ("problem-list-item", "Problem List Item")
            } else {
                ("encounter-diagnosis", "Encounter Diagnosis")
            };
            json!({
                "clinicalStatus": concept(&hl7("condition-clinical"), Some(&r.t("clinical_status").unwrap_or_else(|| "active".into())), None, None),
                "category": [concept(&hl7("condition-category"), Some(cat), Some(cat_words), None)],
                "code": concept(&system, r.t("code").as_deref(), None, r.t("text").as_deref()), "subject": r.patient(), "encounter": r.visit(), "recordedDate": r.at("created_at"),
            })
        }
        "AllergyIntolerance" => json!({
            "clinicalStatus": concept(&hl7("allergyintolerance-clinical"), Some(&r.t("clinical_status").unwrap_or_else(|| "active".into())), None, None), "type": "allergy",
            "category": [one_of(r.t("category"), &["food", "medication", "environment", "biologic"])],
            "criticality": one_of(r.t("criticality"), &["low", "high", "unable-to-assess"]), "code": {"text": r.t("allergen")}, "patient": r.patient(), "encounter": r.visit(),
            "recordedDate": r.at("created_at"), "reaction": r.t("reaction").map(|x| json!([{"manifestation": [{"text": x}]}])),
        }),
        "Observation" => {
            let (category, name, unit) = (r.t("category").unwrap_or_default(), sentence(&r.t("code").unwrap_or_default()), r.t("unit"));
            let per = r.n("per").unwrap_or(1);
            // Only units already in UCUM carry a code; lab units are as the lab writes them.
            let coded = category == "vital-signs";
            let amount = |n: i64| json!({"value": decimal(n, per), "unit": unit, "system": (coded && unit.is_some()).then_some(UCUM), "code": if coded { unit.clone() } else { None }});
            let loinc = r.t("loinc");
            json!({
                "status": one_of(Some(status), &["registered", "preliminary", "final", "amended", "corrected", "cancelled", "entered-in-error"]).unwrap_or_else(|| "final".into()),
                "category": [concept(&hl7("observation-category"), Some(&category), Some(&sentence(&category)), None)],
                "code": match &loinc { Some(l) => concept(LOINC, Some(l), None, Some(&name)), None => concept("", None, None, Some(&name)) },
                "subject": r.patient(), "encounter": r.visit(), "effectiveDateTime": r.at("effective_at"), "performer": [org.itself()],
                "valueQuantity": r.n("value").map(amount), "valueString": if r.n("value").is_none() { r.t("words") } else { None },
                "interpretation": one_of(r.t("interpretation"), &["N", "L", "H", "LL", "HH", "A", "AA"]).map(|c| json!([concept(&hl7("v3-ObservationInterpretation"), Some(&c), None, None)])),
                "referenceRange": [{"low": r.n("low").map(amount), "high": r.n("high").map(amount), "text": r.t("usual")}],
            })
        }
        "MedicationRequest" => {
            let join = |v: Vec<Option<String>>, by: &str| v.into_iter().flatten().collect::<Vec<_>>().join(by);
            let dose = r.n("dose_quantity").map(|n| join(vec![Some(n.to_string()), r.t("dose_unit")], " "));
            let days = r.n("duration_days");
            json!({
                "identifier": [org.number("prescription", r.t("prescription_no").map(|n| format!("{n}-{}", r.n("sort").unwrap_or(0))))],
                "status": match status.as_str() { "cancelled" => "cancelled", "completed" | "dispensed" => "completed", _ => "active" }, "intent": "order",
                "medicationCodeableConcept": {"text": join(vec![r.t("medicine_name"), r.t("strength"), r.t("form")], " ")},
                "subject": r.patient(), "encounter": r.visit(), "authoredOn": r.at("issued_at"), "requester": r.link("Practitioner", "practitioner_id", "doctor"),
                "dosageInstruction": [{
                    "text": join(vec![dose, r.t("frequency"), r.t("timing"), days.map(|d| format!("for {d} days")), r.t("instructions")], ", "), "route": {"text": r.t("route")},
                }],
                "dispenseRequest": {
                    "quantity": {"value": r.n("quantity")},
                    "expectedSupplyDuration": days.map(|d| json!({"value": d, "unit": "days", "system": UCUM, "code": "d"})),
                },
            })
        }
        "DiagnosticReport" => {
            let lab = r.t("section").as_deref() == Some("LAB");
            let (code, words) = if lab { ("LAB", "Laboratory") } else { ("RAD", "Radiology") };
            let parts = [("Findings", r.t("findings")), ("Impression", if lab { None } else { r.t("conclusion") }), ("Advice", r.t("advice"))];
            let text = parts.into_iter().filter_map(|(l, t)| t.map(|t| format!("{l}: {t}"))).collect::<Vec<_>>().join("\n\n");
            json!({
                "identifier": [org.number(if lab { "lab-order" } else { "scan" }, r.t("number"))], "status": status,
                "category": [concept(&hl7("v2-0074"), Some(code), Some(words), None)],
                "code": if lab { concept(LOINC, Some("11502-2"), Some("Laboratory report"), Some("Laboratory report")) } else { json!({"text": r.t("title")}) },
                "subject": r.patient(), "encounter": r.visit(), "effectiveDateTime": r.at("taken_at"), "issued": r.at("issued_at"), "performer": [org.itself()],
                "result": extra, "conclusion": r.t("conclusion"),
                "presentedForm": (!lab && !text.is_empty()).then(|| json!([{"contentType": "text/plain; charset=utf-8", "data": base64(text.as_bytes()), "title": "Report"}])),
            })
        }
        _ => more::map(org, kind, r, extra),
    };
    v["resourceType"] = json!(kind);
    v["id"] = json!(r.t("id"));
    // `updated_at` is the sync clock: milliseconds above a 16-bit counter.
    v["meta"] = json!({"lastUpdated": r.n("updated_at").map(|h| instant(h >> 16))});
    clean(v)
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3)
        .flat_map(|c| {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            (0..4).map(move |i| if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' })
        })
        .collect()
}

fn organization(org: &Org) -> Value {
    json!({
        "resourceType": "Organization", "id": org.slug, "identifier": [{"system": "urn:clinicflow:organization", "value": org.slug}], "active": true,
        "type": [concept(&hl7("organization-type"), Some("prov"), Some("Healthcare Provider"), None)], "name": org.name,
    })
}

#[derive(Debug, Clone, Default)]
pub struct Search {
    pub id: Option<String>,
    pub patient: Option<String>,
    pub encounter: Option<String>,
    /// SQL comparison and Unix ms.
    pub updated: Vec<(&'static str, i64)>,
    pub count: i64,
    pub offset: i64,
    /// Bulk export: in the order of their ids, after this one. No total is counted.
    pub after: Option<String>,
}

pub struct Found {
    pub total: i64,
    pub resources: Vec<Value>,
}

/// Search one type, newest change first. `who` names the key, for each patient's "Who opened".
pub async fn search(db: &Db, org: &Org, kind: &str, s: &Search, who: &str) -> Result<Found> {
    let (found, patients) = fetch(db, org, kind, s).await?;
    log(db, &patients, who, kind).await?;
    Ok(found)
}

/// What was found and whose it is.
type Fetched<'a> = Pin<Box<dyn Future<Output = Result<(Found, BTreeSet<String>)>> + Send + 'a>>;

/// Boxed, since a note's sections look for other types.
fn fetch<'a>(db: &'a Db, org: &'a Org, kind: &'a str, s: &'a Search) -> Fetched<'a> {
    Box::pin(fetch_now(db, org, kind, s))
}

async fn fetch_now(db: &Db, org: &Org, kind: &str, s: &Search) -> Result<(Found, BTreeSet<String>)> {
    if kind == "Organization" {
        let hit = s.patient.is_none() && s.encounter.is_none() && s.id.as_ref().is_none_or(|i| *i == org.slug);
        let resources = if hit && s.offset == 0 && s.count > 0 { vec![clean(organization(org))] } else { vec![] };
        return Ok((Found { total: i64::from(hit), resources }, BTreeSet::new()));
    }
    let base = sql(kind).ok_or(StoreError::NotFound)?;
    let mut cond = String::from("1 = 1");
    let texts = [("id", &s.id), ("patient_id", &s.patient), ("encounter_id", &s.encounter)];
    for (c, v) in &texts {
        if v.is_some() {
            cond += &format!(" AND x.{c} = ?");
        }
    }
    for (op, _) in &s.updated {
        cond += &format!(" AND x.updated_at {op} ?");
    }
    // Compare on whole milliseconds: `>` skips the counter part, `<=` includes it.
    if s.after.is_some() {
        cond += " AND x.id > ?";
    }
    let clock = |(op, ms): &(&str, i64)| if matches!(*op, ">" | "<=") { (ms << 16) | 0xFFFF } else { ms << 16 };
    let order = if s.after.is_some() { "x.id" } else { "x.updated_at DESC, x.id" };
    let count = db.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM ({base}) x WHERE {cond}"));
    let page = db.sql(&format!("SELECT x.* FROM ({base}) x WHERE {cond} ORDER BY {order} LIMIT ? OFFSET ?"));
    let (mut c, mut p) = (sqlx::query_scalar::<_, i64>(&count), sqlx::query(&page));
    for v in texts.iter().filter_map(|t| t.1.as_ref()) {
        c = c.bind(v);
        p = p.bind(v);
    }
    for u in &s.updated {
        c = c.bind(clock(u));
        p = p.bind(clock(u));
    }
    let total = match &s.after {
        Some(a) => {
            p = p.bind(a);
            0
        }
        None => c.fetch_one(db.pool()).await?,
    };
    let rows: Vec<R> = p.bind(s.count).bind(s.offset).fetch_all(db.pool()).await?.into_iter().map(R).collect();
    let mut resources = Vec::with_capacity(rows.len());
    let mut patients = BTreeSet::new();
    for r in &rows {
        patients.extend(r.t("patient_id"));
        let more = extra(db, org, kind, r).await?;
        resources.push(map(org, kind, r, more));
    }
    Ok((Found { total, resources }, patients))
}

async fn log(db: &Db, patients: &BTreeSet<String>, who: &str, what: &str) -> Result<()> {
    for p in patients {
        patient_record::log_access(db, p, None, "fhir", Some(&format!("{what} read by {who} (data sharing)"))).await?;
    }
    Ok(())
}

pub async fn read(db: &Db, org: &Org, kind: &str, id: &str, who: &str) -> Result<Value> {
    let s = Search { id: Some(id.into()), count: 1, ..Default::default() };
    search(db, org, kind, &s, who).await?.resources.pop().ok_or(StoreError::NotFound)
}

/// Most records of one type in a whole-patient answer.
const EVERYTHING: i64 = 1_000;

/// The patient with all their records, the doctors and clinics they name, and the company.
pub async fn everything(db: &Db, org: &Org, patient: &str, who: &str) -> Result<Vec<Value>> {
    let one = Search { id: Some(patient.into()), count: 1, ..Default::default() };
    let mut out = fetch(db, org, "Patient", &one).await?.0.resources;
    if out.is_empty() {
        return Err(StoreError::NotFound);
    }
    let s = Search { patient: Some(patient.into()), count: EVERYTHING, ..Default::default() };
    // Who opened the record is not part of it.
    for kind in TYPES[PATIENT + 1..].iter().filter(|k| **k != "AuditEvent") {
        let f = fetch(db, org, kind, &s).await?.0;
        if f.total > EVERYTHING {
            return Err(StoreError::Invalid(format!("This patient has more than {EVERYTHING} {kind} records. Search each type by patient instead.")));
        }
        out.extend(f.resources);
    }
    let text = Value::Array(out.clone()).to_string();
    let all = Search { count: 100_000, ..Default::default() };
    for kind in ["Practitioner", "Location", "Medication"] {
        for r in fetch(db, org, kind, &all).await?.0.resources {
            if r["id"].as_str().is_some_and(|i| text.contains(&format!("\"{kind}/{i}\""))) {
                out.push(r);
            }
        }
    }
    out.push(clean(organization(org)));
    log(db, &BTreeSet::from([patient.to_owned()]), who, "The whole record").await?;
    Ok(out)
}

// ---------------------------------------------------------------- a visit as one document (port step 9f)

const NRCES: &str = "https://nrces.in/ndhm/fhir/r4/StructureDefinition";

/// Most resources in one document.
const DOCUMENT: usize = 300;

fn references(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            out.extend(o.get("reference").and_then(Value::as_str).map(String::from));
            o.values().for_each(|v| references(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| references(v, out)),
        _ => {}
    }
}

/// Keep the words of a reference that leads nowhere inside the document, not the link.
fn unlink(v: &mut Value, inside: &BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            if o.get("reference").and_then(Value::as_str).is_some_and(|r| !inside.contains(r)) {
                o.remove("reference");
            }
            o.values_mut().for_each(|v| unlink(v, inside));
        }
        Value::Array(a) => a.iter_mut().for_each(|v| unlink(v, inside)),
        _ => {}
    }
}

fn words(text: &str) -> Value {
    let safe = text.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\n', "<br/>");
    json!({"status": "generated", "div": format!("<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>{safe}</p></div>")})
}

/// The signed consultation of a visit as an NRCeS "OP consultation" document: the note first, then everything it points
/// at, so it can be read on its own. `NotFound` when no note was signed.
pub async fn consultation(db: &Db, org: &Org, encounter_id: &str) -> Result<Value> {
    let q = db.sql(&format!(
        "SELECT {NOTE} FROM clinical_notes WHERE encounter_id = ? AND status = 'final' AND deleted_at IS NULL ORDER BY note_version DESC LIMIT 1"
    ));
    let note = R(sqlx::query(&q).bind(encounter_id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?);
    let patient = note.t("patient_id").ok_or(StoreError::NotFound)?;
    let (composition, found) = compose(db, org, &note).await?;

    // Follow what each resource points at until nothing new is named.
    let name = |r: &Value| format!("{}/{}", r["resourceType"].as_str().unwrap_or(""), r["id"].as_str().unwrap_or(""));
    let mut inside: BTreeSet<String> = found.iter().map(name).collect();
    inside.insert(name(&composition));
    let mut asked = inside.clone();
    let mut all = vec![composition];
    all.extend(found);
    let mut i = 0;
    while i < all.len() && all.len() < DOCUMENT {
        let mut named = vec![];
        references(&all[i], &mut named);
        i += 1;
        for r in named {
            let Some((kind, id)) = r.split_once('/') else { continue };
            if !asked.insert(r.clone()) || !TYPES.contains(&kind) {
                continue;
            }
            if let Some(x) = fetch(db, org, kind, &Search { id: Some(id.into()), count: 1, ..Default::default() }).await?.0.resources.pop() {
                inside.insert(r);
                all.push(x);
            }
        }
    }
    if !inside.contains(&format!("Patient/{patient}")) {
        return Err(StoreError::Invalid("The visit's patient record is missing".into()));
    }
    let base = format!("https://clinicflow.invalid/{}", org.slug);
    let entries: Vec<Value> = all
        .into_iter()
        .map(|mut r| {
            unlink(&mut r, &inside);
            json!({"fullUrl": format!("{base}/{}", name(&r)), "resource": clean(r)})
        })
        .collect();
    Ok(json!({
        "resourceType": "Bundle", "id": clinicflow_domain::new_id(), "meta": {"profile": [format!("{NRCES}/DocumentBundle")]}, "type": "document",
        "identifier": {"system": org.system("document"), "value": clinicflow_domain::new_id()}, "timestamp": instant(now_ms()), "entry": entries,
    }))
}

/// A signed note as a Composition, and the records its sections name.
async fn compose(db: &Db, org: &Org, note: &R) -> Result<(Value, Vec<Value>)> {
    let encounter_id = &note.t("encounter_id").ok_or(StoreError::NotFound)?;
    let patient = note.t("patient_id").ok_or(StoreError::NotFound)?;
    let of_visit = Search { encounter: Some(encounter_id.into()), count: 100, ..Default::default() };
    let of_patient = Search { patient: Some(patient.clone()), count: 100, ..Default::default() };
    let mut found: Vec<Value> = Vec::new();
    let mut links = std::collections::BTreeMap::new();
    for (kind, search) in [("Condition", &of_visit), ("AllergyIntolerance", &of_patient), ("Observation", &of_visit), ("MedicationRequest", &of_visit)] {
        let mut list = fetch(db, org, kind, search).await?.0.resources;
        match kind {
            // The lab's values go in the lab's own report.
            "Observation" => list.retain(|o| o["category"][0]["coding"][0]["code"] == "vital-signs"),
            "AllergyIntolerance" => list.retain(|a| a["clinicalStatus"]["coding"][0]["code"] == "active"),
            "MedicationRequest" => list.retain(|m| m["status"] != "cancelled"),
            _ => {}
        }
        links.insert(kind, list.iter().map(|r| reference(kind, r["id"].as_str(), None)).collect::<Vec<_>>());
        found.extend(list);
    }
    let q = db.sql(
        "SELECT i.display FROM lab_order_items i JOIN lab_orders o ON o.id = i.lab_order_id WHERE o.encounter_id = ? AND o.status NOT IN ('draft', 'cancelled') \
            AND i.status <> 'cancelled' AND i.deleted_at IS NULL AND o.deleted_at IS NULL \
         UNION ALL \
         SELECT s.name FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services s ON s.id = e.radiology_service_id \
            WHERE o.encounter_id = ? AND e.status <> 'cancelled' AND e.deleted_at IS NULL AND o.deleted_at IS NULL",
    );
    let tests: Vec<String> = sqlx::query_scalar(&q).bind(encounter_id).bind(encounter_id).fetch_all(db.pool()).await?;

    let section = |code: &str, title: &str, text: Option<String>, kind: &str| {
        let entry = links.get(kind).cloned().unwrap_or_default();
        (text.is_some() || !entry.is_empty())
            .then(|| json!({"title": title, "code": concept(SNOMED, Some(code), Some(title), Some(title)), "text": text.as_deref().map(words), "entry": entry}))
    };
    let plan = [note.t("assessment"), note.t("plan"), note.t("advice")].into_iter().flatten().collect::<Vec<_>>().join("\n");
    let author = if note.t("practitioner_id").is_some() { note.link("Practitioner", "practitioner_id", "") } else { org.itself() };
    let id = note.t("id").unwrap_or_default();
    let composition = clean(json!({
        "resourceType": "Composition", "id": id,
        "meta": {"profile": [format!("{NRCES}/OPConsultRecord")], "lastUpdated": note.n("updated_at").map(|h| instant(h >> 16))},
        "identifier": org.number("consultation", Some(id.clone())), "status": if note.n("note_version").unwrap_or(1) > 1 { "amended" } else { "final" },
        "type": concept(SNOMED, Some("371530004"), Some("Clinical consultation report"), Some("Clinical consultation report")),
        "subject": note.patient(), "encounter": note.visit(), "date": note.at("finalized_at").or_else(|| note.n("updated_at").map(|h| instant(h >> 16))),
        "author": [author], "title": "Consultation note", "custodian": org.itself(),
        "section": [
            section("422843007", "Chief complaints", note.t("chief_complaint"), ""),
            section("371529009", "Medical history", note.t("history"), "Condition"),
            section("722446000", "Allergies", None, "AllergyIntolerance"),
            section("425044008", "Physical examination", note.t("examination"), "Observation"),
            section("721963009", "Investigation advice", (!tests.is_empty()).then(|| tests.join("\n")), ""),
            section("721912009", "Medications", None, "MedicationRequest"),
            section("736271009", "Assessment and plan", (!plan.is_empty()).then_some(plan), ""),
        ],
    }));
    Ok((composition, found))
}

// ---------------------------------------------------------------- access keys

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Key {
    pub id: String,
    pub name: String,
    pub created_by_name: Option<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

pub async fn keys(db: &Db) -> Result<Vec<Key>> {
    Ok(sqlx::query_as(
        "SELECT k.id, k.name, u.name AS created_by_name, k.created_at, k.last_used_at FROM fhir_keys k LEFT JOIN users u ON u.id = k.created_by ORDER BY k.created_at DESC",
    )
    .fetch_all(db.pool())
    .await?)
}

pub async fn add_key(db: &Db, name: &str, secret: &str, user_id: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(StoreError::Invalid("Name the system that will use the key".into()));
    }
    sqlx::query(&db.sql("INSERT INTO fhir_keys (id, name, key_hash, created_by, created_at) VALUES (?, ?, ?, ?, ?)"))
        .bind(clinicflow_domain::new_id())
        .bind(name)
        .bind(hash(secret))
        .bind(user_id)
        .bind(now_ms())
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn remove_key(db: &Db, id: &str) -> Result<()> {
    let n = sqlx::query(&db.sql("DELETE FROM fhir_keys WHERE id = ?")).bind(id).execute(db.pool()).await?.rows_affected();
    if n == 0 { Err(StoreError::NotFound) } else { Ok(()) }
}

/// The name of the system a key belongs to.
pub async fn use_key(db: &Db, secret: &str) -> Result<String> {
    let q = db.sql("UPDATE fhir_keys SET last_used_at = ? WHERE key_hash = ? RETURNING name");
    sqlx::query_scalar(&q).bind(now_ms()).bind(hash(secret)).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_the_standard() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("₹", "4oK5")] {
            assert_eq!(super::base64(a.as_bytes()), b);
        }
    }
}
