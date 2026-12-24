//! The WhatsApp templates ClinicFlow sends (today's config/whatsapp.php, port step 8d): the wording it recommends, what
//! Meta says about each, and sending the missing ones for approval. In every body {{1}} is the patient's first name,
//! {{2}} the detail and {{3}} the clinic.

use crate::graph::GraphError;
use crate::whatsapp::{Result, WaError, WhatsApp};
use clinicflow_store::repo::whatsapp::{self as wa, Number, Template};
use clinicflow_store::{Db, Tenant};
use serde::Serialize;
use serde_json::{Value, json};

/// A template ClinicFlow needs.
pub struct Wanted {
    pub event: &'static str,
    pub name: &'static str,
    /// What it is for, as staff read it.
    pub label: &'static str,
    pub body: &'static str,
    kind: Kind,
}

enum Kind {
    /// With a button to the patient portal, when the clinic has one.
    Portal(&'static str),
    Replies(&'static [&'static str]),
    Plain,
    /// A PDF above the text.
    Document,
    /// Meta writes the text of sign-in codes itself.
    Code,
}

const fn t(event: &'static str, name: &'static str, label: &'static str, kind: Kind, body: &'static str) -> Wanted {
    Wanted { event, name, label, body, kind }
}

pub const WANTED: &[Wanted] = &[
    t("portal.code", "cf_login_code", "Sign-in code for booking and the portal", Kind::Code, ""),
    t(
        "appointment.booked",
        "cf_appointment_booked",
        "Booking made",
        Kind::Portal("View booking"),
        "Hello {{1}}, thank you for booking with us. Your appointment details are {{2}} at {{3}}. Please arrive ten minutes early and bring any previous prescriptions or reports with you.",
    ),
    t(
        "appointment.confirmed",
        "cf_appointment_confirmed",
        "Booking confirmed",
        Kind::Portal("View booking"),
        "Hello {{1}}, your appointment has been confirmed. The details are {{2}} at {{3}}. Please arrive ten minutes early, and reply to this message if you need to make any changes.",
    ),
    t(
        "appointment.rescheduled",
        "cf_appointment_rescheduled",
        "Booking moved",
        Kind::Portal("View booking"),
        "Hello {{1}}, your appointment has been moved to a new time. The new details are {{2}} at {{3}}. Reply to this message if the new time does not suit you.",
    ),
    t(
        "appointment.cancelled",
        "cf_appointment_cancelled",
        "Booking cancelled",
        Kind::Portal("View booking"),
        "Hello {{1}}, your appointment for {{2}} at {{3}} has been cancelled. If you would like to book another time, simply reply to this message and we will help you.",
    ),
    t(
        "appointment.reminder",
        "cf_appointment_reminder",
        "Booking reminder",
        Kind::Replies(&["Confirm", "Cancel", "Reschedule"]),
        "Hello {{1}}, this is a friendly reminder about your upcoming appointment: {{2}} at {{3}}. Please use the buttons below to confirm, cancel or reschedule your visit.",
    ),
    t(
        "followup.reminder",
        "cf_followup_reminder",
        "Follow-up visit due",
        Kind::Replies(&["Book follow-up"]),
        "Hello {{1}}, it is time for your follow-up visit as advised by the doctor: {{2}} at {{3}}. Tap the button below to book a convenient time for your follow-up.",
    ),
    t(
        "encounter.arrived",
        "cf_token_issued",
        "Token given",
        Kind::Portal("View token"),
        "Hello {{1}}, welcome to the clinic. Your token is {{2}} at {{3}}. Please take a seat in the waiting area, and we will send you a message when your turn is close.",
    ),
    t(
        "queue.approaching",
        "cf_queue_approaching",
        "Turn is near",
        Kind::Portal("View token"),
        "Hello {{1}}, your turn is coming up soon: {{2}} at {{3}}. Please make your way to the waiting area near the consultation room so you do not miss your call.",
    ),
    t(
        "queue.token_called",
        "cf_token_called",
        "It is your turn",
        Kind::Portal("View token"),
        "Hello {{1}}, it is now your turn to see the doctor: {{2}} at {{3}}. Please go to the consultation room now, and show this message to the staff if they ask.",
    ),
    t(
        "consultation.finalized",
        "cf_visit_summary",
        "Visit summary",
        Kind::Portal("View visit"),
        "Hello {{1}}, thank you for visiting us today. Your visit summary is now ready: {{2}} at {{3}}. Please follow the doctor's advice, and reply to this message if you have any questions.",
    ),
    t(
        "prescription.sent",
        "cf_prescription",
        "Prescription (PDF)",
        Kind::Document,
        "Hello {{1}}, here is your prescription from your visit on {{2}} at {{3}}. Please follow the doctor's advice, and reply to this message if you have any questions.",
    ),
    t(
        "lab.report_released",
        "cf_lab_report",
        "Lab report ready",
        Kind::Portal("View report"),
        "Hello {{1}}, your lab test report is now ready: {{2}} at {{3}}. You can collect a copy at the clinic or reply to this message, and our team will help you with the next steps.",
    ),
    t(
        "radiology.report_released",
        "cf_scan_report",
        "Scan report ready",
        Kind::Portal("View report"),
        "Hello {{1}}, your scan report is now ready: {{2}} at {{3}}. You can collect a copy at the clinic or reply to this message, and our team will help you with the next steps.",
    ),
    t(
        "payment.link",
        "cf_payment_link",
        "Link to pay online",
        Kind::Plain,
        "Hello {{1}}, you can pay your clinic bill online: {{2}} for {{3}}. The link works for three days. If you have already paid at the clinic, please ignore this message.",
    ),
    t(
        "payment.received",
        "cf_payment_received",
        "Payment received",
        Kind::Portal("View bill"),
        "Hello {{1}}, thank you for your payment. We have received {{2}} at {{3}}. Please keep this message for your records, and reply if you need a printed receipt.",
    ),
    t(
        "payment.refunded",
        "cf_payment_refunded",
        "Refund given",
        Kind::Portal("View bill"),
        "Hello {{1}}, your refund has been processed: {{2}} at {{3}}. Depending on your bank, it may take a few working days to reach your account. Reply to this message if you have questions.",
    ),
    t(
        "billing.dues_reminder",
        "cf_dues_reminder",
        "Unpaid bill",
        Kind::Portal("View bill"),
        "Hello {{1}}, this is a gentle reminder about your pending bill: {{2}} at {{3}}. You can pay at the clinic on your next visit, or reply to this message if you have any questions.",
    ),
    t(
        "visit.feedback_request",
        "cf_visit_feedback",
        "Rate the visit",
        Kind::Replies(&["Rate my visit"]),
        "Hello {{1}}, thank you for your recent visit: {{2}} at {{3}}. We would love to hear how it went. It takes only a few seconds, and your feedback helps us improve our care.",
    ),
];

/// The approved template for a patient message (the names of today's ClinicFlow, so existing approvals carry over).
pub fn template_name(event: &str) -> Option<&'static str> {
    WANTED.iter().find(|w| w.event == event && w.event != "portal.code").map(|w| w.name)
}

/// A file Meta's reviewers see for a template with a document.
fn sample_pdf() -> Vec<u8> {
    let mut p = clinicflow_domain::pdf::Pdf::new("Sample prescription");
    for l in ["Al Shifa Clinic", "Prescription for a sample patient", "1. Paracetamol 650 mg, 1 morning, 1 night, 3 days, after food"] {
        p.block(clinicflow_domain::pdf::MARGIN, 11.0, false, 340.0, l);
    }
    p.finish()
}

impl Wanted {
    /// What Meta gets. `portal` is the address of the clinic's patient portal; `file` the handle of a sample PDF.
    fn components(&self, portal: Option<&str>, file: Option<&str>) -> Value {
        if matches!(self.kind, Kind::Code) {
            return json!([
                {"type": "BODY", "add_security_recommendation": true},
                {"type": "FOOTER", "code_expiration_minutes": 10},
                {"type": "BUTTONS", "buttons": [{"type": "OTP", "otp_type": "COPY_CODE", "text": "Copy code"}]},
            ]);
        }
        let mut c =
            vec![json!({"type": "BODY", "text": self.body, "example": {"body_text": [["Ravi", "24 Dec 2026, 10:30 with Dr. Anu Mathew", "City Clinic"]]}})];
        match (&self.kind, portal, file) {
            (Kind::Portal(text), Some(url), _) => c.push(json!({"type": "BUTTONS", "buttons": [{"type": "URL", "text": text, "url": url}]})),
            (Kind::Replies(texts), ..) => {
                let b: Vec<Value> = texts.iter().map(|t| json!({"type": "QUICK_REPLY", "text": t})).collect();
                c.push(json!({"type": "BUTTONS", "buttons": b}));
            }
            (Kind::Document, _, Some(h)) => c.insert(0, json!({"type": "HEADER", "format": "DOCUMENT", "example": {"header_handle": [h]}})),
            _ => {}
        }
        Value::Array(c)
    }

    fn category(&self) -> &'static str {
        if matches!(self.kind, Kind::Code) { "AUTHENTICATION" } else { "UTILITY" }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub name: &'static str,
    pub label: &'static str,
    pub body: &'static str,
    /// approved | waiting | rejected | missing | stopped
    pub status: &'static str,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct List {
    pub rows: Vec<Row>,
    pub checked_at: Option<i64>,
    /// How many can be sent for approval now.
    pub to_send: usize,
}

fn word(meta: &str) -> &'static str {
    match meta {
        "APPROVED" => "approved",
        "REJECTED" => "rejected",
        "PAUSED" | "DISABLED" | "PENDING_DELETION" | "DELETED" | "LIMIT_EXCEEDED" => "stopped",
        _ => "waiting",
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Submitted {
    pub sent: usize,
    /// "Rate the visit: why Meta refused".
    pub failed: Vec<String>,
}

impl WhatsApp {
    async fn connected(&self, db: &Db) -> Result<(Number, String)> {
        let n = wa::numbers(db).await?.into_iter().find(|n| n.is_active == 1).ok_or_else(|| WaError::Conflict("WhatsApp is not connected".into()))?;
        let token = self.token(db, &n).await?;
        Ok((n, token))
    }

    /// Ask Meta how each template stands and remember it.
    pub async fn check_templates(&self, tenant: &Tenant) -> Result<List> {
        let db = self.tenants.db(tenant).await?;
        let (n, token) = self.connected(&db).await?;
        let found: Vec<Template> = self
            .at(&token)
            .templates(&token, &n.waba_id)
            .await?
            .into_iter()
            .map(|v| {
                let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
                let buttons = v["components"].as_array().into_iter().flatten().flat_map(|c| c["buttons"].as_array().into_iter().flatten());
                // Templates approved for today's app link to the clinic's page by its name.
                let link = buttons.clone().any(|b| b["type"] == "URL" && b["url"].as_str().is_some_and(|u| u.contains("{{")));
                let otp = v["category"] == "AUTHENTICATION";
                Template {
                    meta_id: text("id"),
                    name: text("name"),
                    language: text("language"),
                    category: text("category"),
                    status: text("status"),
                    reason: v["rejected_reason"].as_str().filter(|r| !r.is_empty() && *r != "NONE").map(str::to_owned),
                    link: (link && !otp).then(|| tenant.slug.clone()),
                    checked_at: 0,
                }
            })
            .collect();
        wa::save_templates(&db, &n.waba_id, &found).await?;
        self.templates(tenant).await
    }

    /// How each template stood when Meta was last asked.
    pub async fn templates(&self, tenant: &Tenant) -> Result<List> {
        let db = self.tenants.db(tenant).await?;
        let Some(n) = wa::numbers(&db).await?.into_iter().find(|n| n.is_active == 1) else {
            return Ok(List { rows: vec![], checked_at: None, to_send: 0 });
        };
        let known = wa::templates(&db, &n.waba_id).await?;
        let rows: Vec<Row> = WANTED
            .iter()
            .map(|w| {
                let t = known.iter().find(|t| t.name == w.name && t.language == "en");
                Row { name: w.name, label: w.label, body: w.body, status: t.map_or("missing", |t| word(&t.status)), reason: t.and_then(|t| t.reason.clone()) }
            })
            .collect();
        let to_send = rows.iter().filter(|r| matches!(r.status, "missing" | "rejected")).count();
        Ok(List { rows, checked_at: known.iter().map(|t| t.checked_at).max(), to_send })
    }

    /// Send the missing and rejected templates to Meta for approval. One that Meta refuses does not stop the others.
    pub async fn submit_templates(&self, tenant: &Tenant, portal: Option<&str>) -> Result<Submitted> {
        let list = self.check_templates(tenant).await?;
        let db = self.tenants.db(tenant).await?;
        let (n, token) = self.connected(&db).await?;
        let known = wa::templates(&db, &n.waba_id).await?;
        let mut out = Submitted::default();
        for r in list.rows.iter().filter(|r| matches!(r.status, "missing" | "rejected")) {
            let Some(w) = WANTED.iter().find(|w| w.name == r.name) else { continue };
            match self.submit(&n, &token, w, portal, known.iter().find(|t| t.name == r.name && t.language == "en")).await {
                Ok(()) => out.sent += 1,
                Err(e) if !e.permanent => return Err(e.into()),
                Err(e) => out.failed.push(format!("{}: {}", w.label, e.message)),
            }
        }
        self.check_templates(tenant).await?;
        Ok(out)
    }

    async fn submit(&self, n: &Number, token: &str, w: &Wanted, portal: Option<&str>, old: Option<&Template>) -> std::result::Result<(), GraphError> {
        let file = match w.kind {
            Kind::Document => Some(self.at(token).sample_file(token, "prescription.pdf", "application/pdf", sample_pdf()).await?),
            _ => None,
        };
        let components = w.components(portal, file.as_deref());
        match old {
            Some(t) => self.at(token).edit_template(token, &t.meta_id, &json!({"components": components})).await,
            None => {
                let body = json!({"name": w.name, "language": "en", "category": w.category(), "components": components});
                self.at(token).create_template(token, &n.waba_id, &body).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clinicflow_store::repo::patient_messages::EVENTS;

    /// Every message a clinic can switch on has a template, and Meta's rules for the text hold.
    #[test]
    fn every_event_has_one() {
        for (event, ..) in EVENTS {
            assert!(template_name(event).is_some(), "{event}");
        }
        for w in WANTED.iter().filter(|w| !matches!(w.kind, Kind::Code)) {
            assert!(EVENTS.iter().any(|e| e.0 == w.event), "{}", w.event);
            for v in ["{{1}}", "{{2}}", "{{3}}"] {
                assert_eq!(w.body.matches(v).count(), 1, "{} {v}", w.name);
            }
            // Meta refuses a text that starts or ends with a variable, or is longer than 1,024 letters.
            assert!(!w.body.starts_with("{{") && !w.body.ends_with("}}") && w.body.len() < 1024, "{}", w.name);
        }
    }

    #[test]
    fn portal_button_only_with_a_portal() {
        let w = WANTED.iter().find(|w| w.name == "cf_lab_report").unwrap();
        assert_eq!(w.components(None, None).as_array().unwrap().len(), 1);
        assert_eq!(w.components(Some("https://x/p/a"), None)[1]["buttons"][0]["url"], "https://x/p/a");
        let p = WANTED.iter().find(|w| w.name == "cf_prescription").unwrap();
        assert_eq!(p.components(None, Some("h1"))[0]["example"]["header_handle"][0], "h1");
    }
}
