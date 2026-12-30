//! What the API sends (only the fields the screens use).

use clinicflow_domain::report::{REPORTS, Report};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    pub name: String,
    pub email: String,
    /// Main role key (today's role keys, e.g. `receptionist`).
    pub role: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    /// The ClinicFlow team is helping as this person.
    #[serde(default)]
    pub helper: Option<String>,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ClinicInfo {
    pub slug: String,
    pub name: String,
    pub modules: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Session {
    /// Empty when the sign-in was taken up again after a refresh (`/me` never sends it).
    #[serde(default)]
    pub token: String,
    pub user: User,
    pub clinic: ClinicInfo,
}

impl Session {
    pub fn has(&self, module: &str) -> bool {
        self.clinic.modules.iter().any(|m| m == module)
    }
    /// May do this (`encounters.check_in`…), as the server decides it.
    pub fn can(&self, permission: &str) -> bool {
        self.user.permissions.iter().any(|p| p == permission)
    }
    /// Holds any of these roles (company and clinic admins always count).
    pub fn is(&self, roles: &[&str]) -> bool {
        self.is_admin() || self.user.roles.iter().chain(std::iter::once(&self.user.role)).any(|r| roles.contains(&r.as_str()))
    }
    pub fn is_admin(&self) -> bool {
        self.user.roles.iter().chain(std::iter::once(&self.user.role)).any(|r| r == "company_admin" || r == "clinic_admin")
    }
    /// The reports this person may open. By permission, not role: Settings › Roles can give or take it.
    pub fn reports(&self) -> Vec<&'static Report> {
        REPORTS.iter().filter(|r| r.in_plan(|m| self.has(m)) && r.allowed(|p| self.can(p.as_str()))).collect()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Practitioner {
    pub id: String,
    pub name: String,
    pub speciality: Option<String>,
    #[serde(default)]
    pub clinic_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Patient {
    pub id: String,
    pub mrn: String,
    pub name: String,
    pub phone: Option<String>,
    pub age: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct EncounterRow {
    pub id: String,
    pub encounter_no: String,
    pub token: Option<String>,
    pub status: String,
    pub patient_name: String,
    pub mrn: String,
    pub age: Option<i64>,
    pub practitioner_id: Option<String>,
    pub practitioner_name: Option<String>,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Charge {
    pub id: String,
    pub description: String,
    pub unit_price: i64,
    pub tax_rate: i64,
    pub quantity: i64,
    pub practitioner_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ReadyCard {
    pub encounter_id: String,
    pub invoice_id: String,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: Option<String>,
    pub practitioner_id: Option<String>,
    pub practitioner_name: Option<String>,
    #[serde(default)]
    pub visit_date: String,
    pub since: i64,
    pub reasons: Vec<String>,
    pub items: Vec<Charge>,
    pub earlier_due: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub category: String,
    pub default_price: i64,
    pub tax_rate: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CreditAccount {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub is_active: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct InvoiceOut {
    pub invoice_id: String,
    pub invoice_no: String,
    pub total: i64,
    pub amount_paid: i64,
    pub balance: i64,
    pub receipt_no: Option<String>,
    pub change: Option<i64>,
    pub billed_to: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Medicine {
    pub id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub unit: String,
    /// Per unit, paise.
    pub mrp: i64,
    pub tax_rate: i64,
    pub schedule: String,
    pub in_stock: i64,
    pub next_batch: Option<String>,
    pub next_expiry: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RxItem {
    pub id: String,
    pub medicine_name: String,
    pub frequency: String,
    pub duration_days: i64,
    pub quantity: i64,
    pub medicine: Option<Medicine>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RxCard {
    pub id: String,
    pub pharmacy_order_id: String,
    /// Medicines kept aside until then.
    #[serde(default)]
    pub held_until: Option<i64>,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: Option<String>,
    pub practitioner_name: Option<String>,
    pub created_at: i64,
    pub items: Vec<RxItem>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Notification {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    /// normal | high
    pub priority: String,
    pub created_at: i64,
    pub read_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WaSession {
    pub driver: String,
    pub app_id: Option<String>,
    pub config_id: Option<String>,
    pub graph_version: String,
    pub ready: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WaNumber {
    pub id: String,
    pub display_phone_number: String,
    pub verified_name: Option<String>,
    pub quality_rating: Option<String>,
    pub is_active: i64,
    pub onboarding_type: String,
    pub contacts_synced_at: Option<i64>,
    pub history_synced_at: Option<i64>,
    pub history_sync_requested_at: Option<i64>,
    pub last_app_echo_at: Option<i64>,
    pub sync_error: Option<String>,
    pub connected_at: i64,
    #[serde(default)]
    pub provider: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Conversation {
    pub id: String,
    pub wa_id: String,
    pub contact_name: Option<String>,
    pub state: String,
    pub bot_paused_until: Option<i64>,
    pub last_message_at: Option<i64>,
    pub last_inbound_at: Option<i64>,
    pub last_message_preview: Option<String>,
    pub unread: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub direction: String,
    pub source: String,
    pub body: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Page, pages_for};
    use clinicflow_domain::roles::{Permission, Role, effective};

    fn session(role: Role, changes: &[(Permission, bool)], modules: &[&str]) -> Session {
        let permissions = effective(role, changes).into_iter().map(|p| p.as_str().to_string()).collect();
        let role = role.as_str().to_string();
        let user =
            User { id: "u".into(), name: "U".into(), email: "u@demo".into(), roles: vec![role.clone()], role, permissions, helper: None, read_only: false };
        Session {
            token: String::new(),
            user,
            clinic: ClinicInfo { slug: "demo".into(), name: "Demo".into(), modules: modules.iter().map(|m| (*m).into()).collect() },
        }
    }

    #[test]
    fn reports_follow_permissions() {
        let every = ["booking", "billing", "pharmacy", "laboratory", "radiology", "whatsapp", "hrm"];
        // The groups someone sees, and how many reports; the menu shows Reports when there is one.
        let see = |s: Session| {
            let list = s.reports();
            assert_eq!(pages_for(&s).contains(&Page::Reports), !list.is_empty());
            let mut groups: Vec<_> = list.iter().map(|r| r.group).collect();
            groups.dedup();
            (groups.join(", "), list.len())
        };
        let all = "Clinic, Patients, Money, Lab and scans, Pharmacy, Staff".to_string();
        for role in Role::ALL {
            let expected = match role {
                Role::CompanyAdmin | Role::ClinicAdmin => (all.clone(), REPORTS.len()),
                // Attendance has its own permission.
                Role::Accountant => (all.clone(), REPORTS.len() - 1),
                Role::PharmacyManager => ("Pharmacy".into(), 9),
                // The H1 register names patients.
                Role::PurchaseOfficer => ("Pharmacy".into(), 8),
                Role::LabManager | Role::Radiologist => ("Lab and scans".into(), 1),
                _ => (String::new(), 0),
            };
            assert_eq!(see(session(role, &[], &every)), expected, "{role:?}");
        }
        let changed = |role, allowed| see(session(role, &[(Permission::ReportsView, allowed)], &every));
        assert_eq!(changed(Role::Receptionist, true).1, REPORTS.len() - 1, "given in Settings");
        assert_eq!(changed(Role::Accountant, false).1, 0, "taken away in Settings");
        assert_eq!(see(session(Role::PurchaseOfficer, &[], &["billing"])).1, 0, "no pharmacy in the plan");
        assert_eq!(see(session(Role::Accountant, &[], &["billing"])).0, "Clinic, Patients, Money, Staff");
    }
}
