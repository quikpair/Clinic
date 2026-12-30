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
    /// Cleaners, helpers, drivers: on the staff list for attendance and salary, with no work in the app.
    SupportStaff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    PatientsView,
    PatientsEdit,
    PatientsMerge,
    ClinicalDocuments,
    EncountersCheckIn,
    BookingsManage,
    VitalsRecord,
    EncountersFinish,
    LabWork,
    LabVerify,
    LabCatalog,
    ScanDesk,
    ScanPerform,
    ScanReport,
    ScanCatalog,
    InvoicesCreate,
    PaymentsCollect,
    InvoicesDiscountAny,
    PaymentsRefund,
    PaymentsGoAhead,
    BillingReports,
    BillingCredit,
    CashViewAll,
    BillingPayouts,
    BillingPackages,
    BillingApproveRefunds,
    ReportsView,
    PharmacySell,
    PharmacyStock,
    PharmacySuppliers,
    PharmacyApproveOrders,
    PharmacyApproveTransfers,
    WhatsAppManage,
    /// Let an AI assistant (Claude, ChatGPT…) act as this person.
    AiConnect,
    /// Staff module: see, correct and approve attendance (doc 13).
    HrmAttendance,
    /// Approve leave, keep the leave types and holidays.
    HrmLeave,
    /// Staff records: designation, joining, documents.
    HrmStaff,
    /// Salaries, advances and salary runs. Not for clinic admins unless a company admin allows it.
    HrmPayroll,
    ExpensesCreate,
    ExpensesApprove,
    WhatsAppReply,
}

impl Role {
    pub const ALL: [Role; 19] = [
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
        Role::SupportStaff,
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
            Role::SupportStaff => "support_staff",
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
            Role::SupportStaff => "Support staff",
        }
    }

    pub fn is_admin(self) -> bool {
        matches!(self, Role::CompanyAdmin | Role::ClinicAdmin)
    }

    pub fn can(self, p: Permission) -> bool {
        use Permission::*;
        match self {
            Role::CompanyAdmin => true,
            // Nobody but the owner and the accountant sees what colleagues earn (doc 13, H-3).
            Role::ClinicAdmin => p != HrmPayroll,
            Role::Receptionist => {
                matches!(p, PatientsView | PatientsEdit | EncountersCheckIn | BookingsManage | InvoicesCreate | PaymentsCollect | WhatsAppReply)
            }
            Role::BookingOperator => matches!(p, PatientsView | PatientsEdit | EncountersCheckIn | BookingsManage | WhatsAppReply),
            Role::BillingStaff => {
                matches!(p, PatientsView | InvoicesCreate | PaymentsCollect | PaymentsRefund | BillingReports | BillingCredit | BillingPackages)
            }
            Role::Accountant => {
                matches!(
                    p,
                    PatientsView
                        | InvoicesCreate
                        | PaymentsCollect
                        | PaymentsRefund
                        | PaymentsGoAhead
                        | BillingReports
                        | BillingCredit
                        | CashViewAll
                        | BillingPayouts
                        | BillingPackages
                        | BillingApproveRefunds
                        | ReportsView
                        | ExpensesCreate
                        | HrmPayroll
                )
            }
            Role::Nurse => matches!(p, PatientsView | EncountersCheckIn | VitalsRecord | ClinicalDocuments),
            Role::Doctor => matches!(p, PatientsView | PatientsEdit | VitalsRecord | EncountersFinish | ClinicalDocuments),
            Role::Pharmacist => matches!(p, PatientsView | PharmacySell | PaymentsCollect | PharmacyStock),
            Role::PharmacyManager => matches!(
                p,
                PatientsView | PharmacySell | PaymentsCollect | PharmacyStock | PharmacySuppliers | PharmacyApproveOrders | PharmacyApproveTransfers
            ),
            Role::LabTechnician => matches!(p, PatientsView | ClinicalDocuments | LabWork),
            Role::LabManager => matches!(p, PatientsView | ClinicalDocuments | LabWork | LabVerify | LabCatalog | PaymentsCollect),
            Role::RadiologyTechnician => matches!(p, PatientsView | ClinicalDocuments | ScanDesk | ScanPerform),
            Role::Radiologist => matches!(p, PatientsView | ClinicalDocuments | ScanDesk | ScanPerform | ScanReport | ScanCatalog | PaymentsCollect),
            Role::PurchaseOfficer => matches!(p, PharmacyStock | PharmacySuppliers),
            Role::InventoryManager | Role::WarehouseManager => matches!(p, PharmacyStock | PharmacyApproveTransfers),
            Role::TvManager | Role::SupportStaff => false,
        }
    }
}

/// Any of the roles allows it.
impl Permission {
    pub const ALL: [Permission; 41] = [
        Permission::PatientsView,
        Permission::PatientsEdit,
        Permission::PatientsMerge,
        Permission::ClinicalDocuments,
        Permission::EncountersCheckIn,
        Permission::BookingsManage,
        Permission::VitalsRecord,
        Permission::EncountersFinish,
        Permission::LabWork,
        Permission::LabVerify,
        Permission::LabCatalog,
        Permission::ScanDesk,
        Permission::ScanPerform,
        Permission::ScanReport,
        Permission::ScanCatalog,
        Permission::InvoicesCreate,
        Permission::PaymentsCollect,
        Permission::InvoicesDiscountAny,
        Permission::PaymentsRefund,
        Permission::PaymentsGoAhead,
        Permission::BillingReports,
        Permission::BillingCredit,
        Permission::CashViewAll,
        Permission::BillingPayouts,
        Permission::BillingPackages,
        Permission::BillingApproveRefunds,
        Permission::ReportsView,
        Permission::PharmacySell,
        Permission::PharmacyStock,
        Permission::PharmacySuppliers,
        Permission::PharmacyApproveOrders,
        Permission::PharmacyApproveTransfers,
        Permission::WhatsAppReply,
        Permission::WhatsAppManage,
        Permission::AiConnect,
        Permission::HrmAttendance,
        Permission::HrmLeave,
        Permission::HrmStaff,
        Permission::HrmPayroll,
        Permission::ExpensesCreate,
        Permission::ExpensesApprove,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::PatientsView => "patients.view",
            Permission::PatientsEdit => "patients.edit",
            Permission::PatientsMerge => "patients.merge",
            Permission::ClinicalDocuments => "documents.clinical",
            Permission::EncountersCheckIn => "encounters.check_in",
            Permission::BookingsManage => "bookings.manage",
            Permission::VitalsRecord => "vitals.record",
            Permission::EncountersFinish => "encounters.finish",
            Permission::LabWork => "lab.work",
            Permission::LabVerify => "lab.verify",
            Permission::LabCatalog => "lab.catalog",
            Permission::ScanDesk => "radiology.register",
            Permission::ScanPerform => "radiology.perform",
            Permission::ScanReport => "radiology.report",
            Permission::ScanCatalog => "radiology.catalog",
            Permission::InvoicesCreate => "invoices.create",
            Permission::PaymentsCollect => "payments.collect",
            Permission::InvoicesDiscountAny => "invoices.discount_any",
            Permission::PaymentsRefund => "payments.refund",
            Permission::PaymentsGoAhead => "payments.override_pay_first",
            Permission::BillingReports => "billing.reports",
            Permission::BillingCredit => "billing.credit",
            Permission::CashViewAll => "cash.view_all",
            Permission::BillingPayouts => "billing.payouts",
            Permission::BillingPackages => "billing.packages",
            Permission::BillingApproveRefunds => "billing.approve_refunds",
            Permission::ReportsView => "reports.view",
            Permission::PharmacySell => "pharmacy.sell",
            Permission::PharmacyStock => "pharmacy.stock",
            Permission::PharmacySuppliers => "pharmacy.suppliers",
            Permission::PharmacyApproveOrders => "pharmacy.approve_orders",
            Permission::PharmacyApproveTransfers => "pharmacy.approve_transfers",
            Permission::WhatsAppReply => "whatsapp.reply",
            Permission::WhatsAppManage => "whatsapp.manage",
            Permission::AiConnect => "ai.connect",
            Permission::HrmAttendance => "hrm.attendance",
            Permission::HrmLeave => "hrm.leave",
            Permission::HrmStaff => "hrm.staff",
            Permission::HrmPayroll => "hrm.payroll",
            Permission::ExpensesCreate => "expenses.create",
            Permission::ExpensesApprove => "expenses.approve",
        }
    }

    pub fn parse(s: &str) -> Option<Permission> {
        Permission::ALL.into_iter().find(|p| p.as_str() == s)
    }

    /// What staff see in Settings › Roles.
    pub fn label(self) -> &'static str {
        match self {
            Permission::PatientsView => "See patients",
            Permission::PatientsEdit => "Register and edit patients",
            Permission::PatientsMerge => "Merge duplicate patients",
            Permission::ClinicalDocuments => "Open clinical documents (lab and scan reports…)",
            Permission::EncountersCheckIn => "Check in, give tokens, call next",
            Permission::BookingsManage => "Book, move and cancel appointments",
            Permission::VitalsRecord => "Take vitals",
            Permission::EncountersFinish => "Finish consultations",
            Permission::LabWork => "Lab: register tests, collect samples, enter results",
            Permission::LabVerify => "Lab: verify results and give reports",
            Permission::LabCatalog => "Lab: change tests, normal values and prices",
            Permission::ScanDesk => "Scans: register, book and cancel",
            Permission::ScanPerform => "Scans: start and finish scans",
            Permission::ScanReport => "Scans: write, sign and amend reports",
            Permission::ScanCatalog => "Scans: change the scan list, prices and rooms",
            Permission::InvoicesCreate => "Make bills",
            Permission::PaymentsCollect => "Take payments",
            Permission::InvoicesDiscountAny => "Give discounts above the usual limit",
            Permission::PaymentsRefund => "Void bills and refund payments",
            Permission::PaymentsGoAhead => "Let a patient go ahead before paying",
            Permission::BillingReports => "See all bills, dues and collections",
            Permission::BillingCredit => "Record payments from insurance and company accounts",
            Permission::CashViewAll => "See everyone's cash drawers",
            Permission::BillingPayouts => "Set doctor shares and pay doctors",
            Permission::BillingPackages => "Keep health packages",
            Permission::BillingApproveRefunds => "Approve large refunds",
            Permission::ReportsView => "See reports and trends",
            Permission::PharmacySell => "Sell at the pharmacy counter",
            Permission::PharmacyStock => "Pharmacy: receive goods and correct stock",
            Permission::PharmacySuppliers => "Pharmacy: pay suppliers and return goods",
            Permission::PharmacyApproveOrders => "Pharmacy: approve large purchase orders",
            Permission::PharmacyApproveTransfers => "Pharmacy: approve stock sent to another clinic",
            Permission::WhatsAppReply => "Reply to patients on WhatsApp",
            Permission::WhatsAppManage => "Connect and manage the WhatsApp number",
            Permission::AiConnect => "Connect an AI assistant that acts as them",
            Permission::HrmAttendance => "See and correct everyone's attendance",
            Permission::HrmLeave => "Approve leave, set leave types and holidays",
            Permission::HrmStaff => "Keep staff records and their documents",
            Permission::HrmPayroll => "See and pay salaries and advances",
            Permission::ExpensesCreate => "Write down and pay expenses",
            Permission::ExpensesApprove => "Approve large expenses",
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Permission::PatientsView | Permission::PatientsEdit | Permission::PatientsMerge | Permission::ClinicalDocuments => "Patients",
            Permission::EncountersCheckIn | Permission::BookingsManage | Permission::VitalsRecord | Permission::EncountersFinish => "Reception and doctor",
            Permission::InvoicesCreate
            | Permission::PaymentsCollect
            | Permission::InvoicesDiscountAny
            | Permission::PaymentsRefund
            | Permission::PaymentsGoAhead
            | Permission::BillingReports
            | Permission::BillingCredit
            | Permission::CashViewAll
            | Permission::BillingPayouts
            | Permission::BillingPackages
            | Permission::BillingApproveRefunds
            | Permission::ReportsView
            | Permission::ExpensesCreate
            | Permission::ExpensesApprove => "Billing",
            Permission::LabWork | Permission::LabVerify | Permission::LabCatalog => "Laboratory",
            Permission::ScanDesk | Permission::ScanPerform | Permission::ScanReport | Permission::ScanCatalog => "Radiology",
            Permission::PharmacySell
            | Permission::PharmacyStock
            | Permission::PharmacySuppliers
            | Permission::PharmacyApproveOrders
            | Permission::PharmacyApproveTransfers => "Pharmacy",
            Permission::WhatsAppReply | Permission::WhatsAppManage => "WhatsApp",
            Permission::AiConnect => "AI assistants",
            Permission::HrmAttendance | Permission::HrmLeave | Permission::HrmStaff | Permission::HrmPayroll => "Staff",
        }
    }
}

/// A role's permissions after the company's changes (`changes`: permission → allowed). Company admins always have
/// everything; their role cannot be changed.
pub fn effective(role: Role, changes: &[(Permission, bool)]) -> Vec<Permission> {
    Permission::ALL
        .into_iter()
        .filter(|p| match changes.iter().find(|(q, _)| q == p) {
            Some((_, allowed)) if role != Role::CompanyAdmin => *allowed,
            _ => role.can(*p),
        })
        .collect()
}

pub fn any_can(roles: &[Role], p: Permission) -> bool {
    roles.iter().any(|r| r.can(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_roles() {
        let rec = effective(Role::Receptionist, &[(Permission::PaymentsCollect, false), (Permission::InvoicesDiscountAny, true)]);
        assert!(!rec.contains(&Permission::PaymentsCollect));
        assert!(rec.contains(&Permission::InvoicesDiscountAny));
        assert!(rec.contains(&Permission::PatientsEdit), "unchanged ones keep the default");
        assert_eq!(effective(Role::CompanyAdmin, &[(Permission::PatientsView, false)]).len(), Permission::ALL.len());
        for p in Permission::ALL {
            assert_eq!(Permission::parse(p.as_str()), Some(p));
        }
    }

    #[test]
    fn permissions() {
        assert!(Role::Receptionist.can(Permission::PaymentsCollect));
        assert!(!Role::Receptionist.can(Permission::InvoicesDiscountAny));
        assert!(!Role::Receptionist.can(Permission::WhatsAppManage));
        assert!(Role::ClinicAdmin.can(Permission::WhatsAppManage));
        assert!(!Role::ClinicAdmin.can(Permission::HrmPayroll) && Role::Accountant.can(Permission::HrmPayroll));
        assert!(Role::Pharmacist.can(Permission::PharmacySell));
        assert!(any_can(&[Role::Nurse, Role::Pharmacist], Permission::PharmacySell));
        for r in Role::ALL {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
    }
}
