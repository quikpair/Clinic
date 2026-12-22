//! Roles and what each may do. Checked in services, API and UI. Keys are today's ClinicFlow role keys
//! (`roles.key`); a user may hold several roles (`user_roles`).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    CompanyAdmin,
    ClinicAdmin,
    Receptionist,
    BookingOperator,
    Doctor,
    Nurse,
    LabTechnician,
    LabManager,
    RadiologyTechnician,
    Radiologist,
    Pharmacist,
    PharmacyManager,
    PurchaseOfficer,
    InventoryManager,
    WarehouseManager,
    BillingStaff,
    Accountant,
    TvManager,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    PatientsView,
    PatientsEdit,
    EncountersCheckIn,
    EncountersFinish,
    InvoicesCreate,
    PaymentsCollect,
    InvoicesDiscountAny,
    PharmacySell,
    WhatsAppManage,
    WhatsAppReply,
}

impl Role {
    pub const ALL: [Role; 18] = [
        Role::CompanyAdmin,
        Role::ClinicAdmin,
        Role::Receptionist,
        Role::BookingOperator,
        Role::Doctor,
        Role::Nurse,
        Role::LabTechnician,
        Role::LabManager,
        Role::RadiologyTechnician,
        Role::Radiologist,
        Role::Pharmacist,
        Role::PharmacyManager,
        Role::PurchaseOfficer,
        Role::InventoryManager,
        Role::WarehouseManager,
        Role::BillingStaff,
        Role::Accountant,
        Role::TvManager,
    ];

    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.as_str() == s)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Role::CompanyAdmin => "company_admin",
            Role::ClinicAdmin => "clinic_admin",
            Role::Receptionist => "receptionist",
            Role::BookingOperator => "booking_operator",
            Role::Doctor => "doctor",
            Role::Nurse => "nurse",
            Role::LabTechnician => "lab_technician",
            Role::LabManager => "lab_manager",
            Role::RadiologyTechnician => "radiology_technician",
            Role::Radiologist => "radiologist",
            Role::Pharmacist => "pharmacist",
            Role::PharmacyManager => "pharmacy_manager",
            Role::PurchaseOfficer => "purchase_officer",
            Role::InventoryManager => "inventory_manager",
            Role::WarehouseManager => "warehouse_manager",
            Role::BillingStaff => "billing_staff",
            Role::Accountant => "accountant",
            Role::TvManager => "tv_manager",
        }
    }

    /// The name staff see.
    pub fn label(self) -> &'static str {
        match self {
            Role::CompanyAdmin => "Company admin",
            Role::ClinicAdmin => "Clinic admin",
            Role::Receptionist => "Reception",
            Role::BookingOperator => "Booking",
            Role::Doctor => "Doctor",
            Role::Nurse => "Nurse",
            Role::LabTechnician => "Lab",
            Role::LabManager => "Lab manager",
            Role::RadiologyTechnician => "Scan",
            Role::Radiologist => "Radiologist",
            Role::Pharmacist => "Pharmacy",
            Role::PharmacyManager => "Pharmacy manager",
            Role::PurchaseOfficer => "Purchase",
            Role::InventoryManager => "Inventory",
            Role::WarehouseManager => "Warehouse",
            Role::BillingStaff => "Billing",
            Role::Accountant => "Accounts",
            Role::TvManager => "TV screens",
        }
    }

    pub fn is_admin(self) -> bool {
        matches!(self, Role::CompanyAdmin | Role::ClinicAdmin)
    }

    pub fn can(self, p: Permission) -> bool {
        use Permission::*;
        match self {
            Role::CompanyAdmin | Role::ClinicAdmin => true,
            Role::Receptionist => matches!(p, PatientsView | PatientsEdit | EncountersCheckIn | InvoicesCreate | PaymentsCollect | WhatsAppReply),
            Role::BookingOperator => matches!(p, PatientsView | PatientsEdit | EncountersCheckIn | WhatsAppReply),
            Role::BillingStaff | Role::Accountant => matches!(p, PatientsView | InvoicesCreate | PaymentsCollect),
            Role::Nurse => matches!(p, PatientsView | EncountersCheckIn),
            Role::Doctor => matches!(p, PatientsView | PatientsEdit | EncountersFinish),
            Role::Pharmacist | Role::PharmacyManager => matches!(p, PatientsView | PharmacySell | PaymentsCollect),
            Role::LabTechnician | Role::LabManager | Role::RadiologyTechnician | Role::Radiologist => matches!(p, PatientsView),
            Role::PurchaseOfficer | Role::InventoryManager | Role::WarehouseManager | Role::TvManager => false,
        }
    }
}

/// Any of the roles allows it.
pub fn any_can(roles: &[Role], p: Permission) -> bool {
    roles.iter().any(|r| r.can(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions() {
        assert!(Role::Receptionist.can(Permission::PaymentsCollect));
        assert!(!Role::Receptionist.can(Permission::InvoicesDiscountAny));
        assert!(!Role::Receptionist.can(Permission::WhatsAppManage));
        assert!(Role::ClinicAdmin.can(Permission::WhatsAppManage));
        assert!(Role::Pharmacist.can(Permission::PharmacySell));
        assert!(any_can(&[Role::Nurse, Role::Pharmacist], Permission::PharmacySell));
        for r in Role::ALL {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
    }
}
