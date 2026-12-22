//! What the API sends (only the fields the screens use).

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    pub name: String,
    pub email: String,
    pub role: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ClinicInfo {
    pub slug: String,
    pub name: String,
    pub modules: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Session {
    pub token: String,
    pub user: User,
    pub clinic: ClinicInfo,
}

impl Session {
    pub fn has(&self, module: &str) -> bool {
        self.clinic.modules.iter().any(|m| m == module)
    }
    pub fn is(&self, roles: &[&str]) -> bool {
        roles.contains(&self.user.role.as_str())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Doctor {
    pub id: String,
    pub name: String,
    pub speciality: String,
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
pub struct VisitRow {
    pub id: String,
    pub token: String,
    pub status: String,
    pub patient_name: String,
    pub mrn: String,
    pub age: Option<i64>,
    pub doctor_id: String,
    pub doctor_name: String,
    pub checked_in_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Charge {
    pub id: String,
    pub name: String,
    pub price: i64,
    pub gst_pct: i64,
    pub qty: i64,
    pub doctor_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ReadyCard {
    pub visit_id: String,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: String,
    pub doctor_id: String,
    pub doctor_name: String,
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
    pub price: i64,
    pub gst_pct: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CreditAccount {
    pub id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct BillOut {
    pub bill_no: String,
    pub total: i64,
    pub paid: i64,
    pub balance: i64,
    pub receipt_no: Option<String>,
    pub change: Option<i64>,
    pub billed_to: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Medicine {
    pub id: String,
    pub name: String,
    pub generic: String,
    pub unit: String,
    pub mrp_per_unit: i64,
    pub gst_pct: i64,
    pub schedule: String,
    pub in_stock: i64,
    pub next_batch: Option<String>,
    pub next_expiry: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RxItem {
    pub id: String,
    pub written_as: String,
    pub dose: String,
    pub days: i64,
    pub qty: i64,
    pub medicine: Option<Medicine>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RxCard {
    pub id: String,
    pub patient_id: String,
    pub patient_name: String,
    pub age: Option<i64>,
    pub mrn: String,
    pub token: String,
    pub doctor_name: String,
    pub created_at: i64,
    pub items: Vec<RxItem>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Notification {
    pub id: String,
    pub title: String,
    pub body: String,
    pub urgent: i64,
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
    pub active: i64,
    pub onboarding_type: String,
    pub contacts_synced_at: Option<i64>,
    pub history_synced_at: Option<i64>,
    pub history_sync_requested_at: Option<i64>,
    pub last_app_echo_at: Option<i64>,
    pub sync_error: Option<String>,
    pub connected_at: i64,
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
    pub kind: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: i64,
}
