//! The prescription of a finished visit as a PDF (port step 5d): opened by staff, opened by the patient in the portal,
//! and sent on WhatsApp when staff press Send.

use super::patient_messages::{self, Tell, when};
use super::{clinical, encounters, patient_record, portal, whatsapp};
use crate::{Db, Result, StoreError};
use clinicflow_domain::prescription::{Line, Paper};

pub const EVENT: &str = "prescription.sent";

pub struct Pdf {
    pub patient_id: String,
    /// "Prescription 24 Dec 2026.pdf".
    pub name: String,
    pub bytes: Vec<u8>,
}

fn joined<'a>(v: impl IntoIterator<Item = Option<&'a String>>) -> String {
    v.into_iter().flatten().filter(|s| !s.trim().is_empty()).cloned().collect::<Vec<_>>().join(", ")
}

pub async fn pdf(db: &Db, encounter_id: &str) -> Result<Pdf> {
    let c = clinical::consultation(db, encounter_id).await?;
    if c.encounter.status != "finished" {
        return Err(StoreError::Conflict("Finish the visit first".into()));
    }
    let (h, e, note) = (c.letterhead, c.encounter, c.note.unwrap_or_default());
    let paper = Paper {
        clinic: h.clinic,
        address: h.address,
        phone: h.phone.unwrap_or_default(),
        doctor: h.doctor.unwrap_or_default(),
        skills: joined([h.qualification.as_ref(), h.speciality.as_ref()]),
        registration: h.registration.unwrap_or_default(),
        about: joined([e.age.map(|a| format!("{a} years")).as_ref(), e.gender.as_ref()]),
        patient: e.patient_name,
        mrn: e.mrn,
        date: when(&e.visit_date),
        allergies: joined(c.allergies.iter().map(|a| Some(&a.allergen))),
        complaint: note.chief_complaint.unwrap_or_default(),
        diagnosis: joined(c.diagnoses.iter().map(|d| Some(&d.text))),
        medicines: c
            .medicines
            .into_iter()
            .map(|m| Line {
                medicine: m.medicine_name,
                frequency: m.frequency.unwrap_or_default(),
                days: m.duration_days,
                instructions: m.instructions.unwrap_or_default(),
            })
            .collect(),
        plan: note.plan.unwrap_or_default(),
        advice: note.advice.unwrap_or_default(),
        follow_up: c.follow_up.map(|f| when(&f.due_date)).unwrap_or_default(),
    };
    let bytes = paper.pdf().map_err(|c| StoreError::Invalid(format!("The PDF cannot show the letter {c}. Print the prescription instead.")))?;
    Ok(Pdf { patient_id: e.patient_id, name: format!("Prescription {}.pdf", paper.date), bytes })
}

/// For the patient's own phone, from the portal.
pub async fn for_patient(db: &Db, phone: &str, patient_id: &str, encounter_id: &str) -> Result<Pdf> {
    portal::allowed(db, phone, patient_id).await?;
    if encounters::get(db, encounter_id).await?.patient_id != patient_id {
        return Err(StoreError::NotFound);
    }
    let p = pdf(db, encounter_id).await?;
    patient_record::log_access(db, patient_id, None, "portal", Some("Prescription")).await?;
    Ok(p)
}

/// Queue it for the patient's WhatsApp. The file is made when it goes out, so it is never older than the note.
pub async fn send(db: &Db, encounter_id: &str, user_id: &str) -> Result<()> {
    let p = pdf(db, encounter_id).await?;
    let clinic = encounters::get(db, encounter_id).await?.clinic_id;
    if whatsapp::active_number_count(db).await? == 0 {
        return Err(StoreError::Conflict("WhatsApp is not connected. Connect a number in Settings first.".into()));
    }
    let mut tx = db.begin().await?;
    let phone: Option<String> = sqlx::query_scalar(&tx.sql("SELECT phone_e164 FROM patients WHERE id = ?")).bind(&p.patient_id).fetch_one(&mut *tx.tx).await?;
    if phone.is_none() {
        return Err(StoreError::Invalid("This patient has no phone number".into()));
    }
    if !patient_messages::is_on(&mut tx, EVENT).await? {
        return Err(StoreError::Invalid("Sending prescriptions is switched off in Settings, Patient messages".into()));
    }
    let like = format!("{EVENT}:{encounter_id}:%");
    let before: Vec<String> = sqlx::query_scalar(&tx.sql("SELECT status FROM patient_messages WHERE dedupe_key LIKE ? AND deleted_at IS NULL"))
        .bind(&like)
        .fetch_all(&mut *tx.tx)
        .await?;
    if before.iter().any(|s| s == "queued") {
        return Err(StoreError::Conflict("It is already on its way".into()));
    }
    let detail = p.name.trim_start_matches("Prescription ").trim_end_matches(".pdf").to_owned();
    let key = format!("{encounter_id}:{}", before.len());
    patient_messages::tell(&mut tx, Tell { event: EVENT, patient_id: &p.patient_id, clinic_id: Some(&clinic), detail, key }).await?;
    tx.commit().await?;
    patient_record::log_access(db, &p.patient_id, Some(user_id), "document", Some("Sent the prescription on WhatsApp")).await
}
