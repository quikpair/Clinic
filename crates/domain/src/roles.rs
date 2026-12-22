//! Roles and what each may do. Checked in services, API and UI.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Reception,
    Nurse,
    Doctor,
    Lab,
    Scan,
    Radiologist,
    Pharmacist,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    PatientsView,
    PatientsEdit,
    VisitsCheckIn,
    VisitsFinish,
    BillsCreate,
    BillsCollect,
    BillsDiscountAny,
    PharmacySell,
    WhatsAppManage,
    WhatsAppReply,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "admin" => Role::Admin,
            "reception" => Role::Reception,
            "nurse" => Role::Nurse,
            "doctor" => Role::Doctor,
            "lab" => Role::Lab,
            "scan" => Role::Scan,
            "radiologist" => Role::Radiologist,
            "pharmacist" => Role::Pharmacist,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Reception => "reception",
            Role::Nurse => "nurse",
            Role::Doctor => "doctor",
            Role::Lab => "lab",
            Role::Scan => "scan",
            Role::Radiologist => "radiologist",
            Role::Pharmacist => "pharmacist",
        }
    }

    pub fn can(self, p: Permission) -> bool {
        use Permission::*;
        match self {
            Role::Admin => true,
            Role::Reception => matches!(p, PatientsView | PatientsEdit | VisitsCheckIn | BillsCreate | BillsCollect | WhatsAppReply),
            Role::Nurse => matches!(p, PatientsView | VisitsCheckIn),
            Role::Doctor => matches!(p, PatientsView | PatientsEdit | VisitsFinish),
            Role::Lab | Role::Scan | Role::Radiologist => matches!(p, PatientsView),
            Role::Pharmacist => matches!(p, PatientsView | PharmacySell | BillsCollect),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions() {
        assert!(Role::Reception.can(Permission::BillsCollect));
        assert!(!Role::Reception.can(Permission::BillsDiscountAny));
        assert!(!Role::Reception.can(Permission::WhatsAppManage));
        assert!(Role::Admin.can(Permission::WhatsAppManage));
        assert!(Role::Pharmacist.can(Permission::PharmacySell));
        assert_eq!(Role::parse("pharmacist"), Some(Role::Pharmacist));
    }
}
