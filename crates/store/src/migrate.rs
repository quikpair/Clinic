//! A small migration runner: the same SQL files run on Postgres and SQLite.

use crate::{Db, Result, now_ms};

pub(crate) const CONTROL: &[(&str, &str)] = &[
    ("control_0001", include_str!("../migrations/control_0001.sql")),
    ("control_0002_platform", include_str!("../migrations/control_0002_platform.sql")),
    ("control_0003_storage", include_str!("../migrations/control_0003_storage.sql")),
    ("control_0004_push_keys", include_str!("../migrations/control_0004_push_keys.sql")),
    ("control_0005_abdm", include_str!("../migrations/control_0005_abdm.sql")),
    ("control_0006_plans", include_str!("../migrations/control_0006_plans.sql")),
    ("control_0007_ai_clients", include_str!("../migrations/control_0007_ai_clients.sql")),
    ("control_0008_addons", include_str!("../migrations/control_0008_addons.sql")),
    ("control_0009_super_admin_two_step", include_str!("../migrations/control_0009_super_admin_two_step.sql")),
];

pub(crate) const TENANT: &[(&str, &str)] = &[
    ("tenant_0001_core", include_str!("../migrations/tenant_0001_core.sql")),
    ("tenant_0002_clinic", include_str!("../migrations/tenant_0002_clinic.sql")),
    ("tenant_0003_whatsapp", include_str!("../migrations/tenant_0003_whatsapp.sql")),
    ("tenant_0004_sync", include_str!("../migrations/tenant_0004_sync.sql")),
    ("tenant_0005_admin", include_str!("../migrations/tenant_0005_admin.sql")),
    ("tenant_0006_patients_doctors", include_str!("../migrations/tenant_0006_patients_doctors.sql")),
    ("tenant_0007_bookings", include_str!("../migrations/tenant_0007_bookings.sql")),
    ("tenant_0008_queue_devices", include_str!("../migrations/tenant_0008_queue_devices.sql")),
    ("tenant_0009_clinical", include_str!("../migrations/tenant_0009_clinical.sql")),
    ("tenant_0010_lab", include_str!("../migrations/tenant_0010_lab.sql")),
    ("tenant_0011_radiology", include_str!("../migrations/tenant_0011_radiology.sql")),
    ("tenant_0012_pharmacy_stock", include_str!("../migrations/tenant_0012_pharmacy_stock.sql")),
    ("tenant_0013_refunds", include_str!("../migrations/tenant_0013_refunds.sql")),
    ("tenant_0014_cash_payouts", include_str!("../migrations/tenant_0014_cash_payouts.sql")),
    ("tenant_0015_packages_approvals", include_str!("../migrations/tenant_0015_packages_approvals.sql")),
    ("tenant_0016_returns_orders", include_str!("../migrations/tenant_0016_returns_orders.sql")),
    ("tenant_0017_patient_messages", include_str!("../migrations/tenant_0017_patient_messages.sql")),
    ("tenant_0018_portal", include_str!("../migrations/tenant_0018_portal.sql")),
    ("tenant_0019_fhir_keys", include_str!("../migrations/tenant_0019_fhir_keys.sql")),
    ("tenant_0020_feedback_push", include_str!("../migrations/tenant_0020_feedback_push.sql")),
    ("tenant_0021_sync_columns", include_str!("../migrations/tenant_0021_sync_columns.sql")),
    ("tenant_0022_abdm", include_str!("../migrations/tenant_0022_abdm.sql")),
    ("tenant_0023_transfers", include_str!("../migrations/tenant_0023_transfers.sql")),
    ("tenant_0024_letters", include_str!("../migrations/tenant_0024_letters.sql")),
    ("tenant_0025_closures", include_str!("../migrations/tenant_0025_closures.sql")),
    ("tenant_0026_stock_levels", include_str!("../migrations/tenant_0026_stock_levels.sql")),
    ("tenant_0027_whatsapp_templates", include_str!("../migrations/tenant_0027_whatsapp_templates.sql")),
    ("tenant_0028_message_choices", include_str!("../migrations/tenant_0028_message_choices.sql")),
    ("tenant_0029_online_payments", include_str!("../migrations/tenant_0029_online_payments.sql")),
    ("tenant_0030_sign_in", include_str!("../migrations/tenant_0030_sign_in.sql")),
    ("tenant_0031_activity_fees", include_str!("../migrations/tenant_0031_activity_fees.sql")),
    ("tenant_0032_help", include_str!("../migrations/tenant_0032_help.sql")),
    ("tenant_0033_doctor_tools", include_str!("../migrations/tenant_0033_doctor_tools.sql")),
    ("tenant_0034_booking_steps", include_str!("../migrations/tenant_0034_booking_steps.sql")),
    ("tenant_0035_accounts", include_str!("../migrations/tenant_0035_accounts.sql")),
    ("tenant_0036_pay_first", include_str!("../migrations/tenant_0036_pay_first.sql")),
    ("tenant_0037_quikpair_family", include_str!("../migrations/tenant_0037_quikpair_family.sql")),
    ("tenant_0038_ai_assistants", include_str!("../migrations/tenant_0038_ai_assistants.sql")),
    ("tenant_0039_staff_push", include_str!("../migrations/tenant_0039_staff_push.sql")),
    ("tenant_0040_barcodes_reservations_procedures", include_str!("../migrations/tenant_0040_barcodes_reservations_procedures.sql")),
    ("tenant_0041_tasks_portal_documents", include_str!("../migrations/tenant_0041_tasks_portal_documents.sql")),
    ("tenant_0042_package_clinics", include_str!("../migrations/tenant_0042_package_clinics.sql")),
    ("tenant_0043_attendance", include_str!("../migrations/tenant_0043_attendance.sql")),
    ("tenant_0044_expenses", include_str!("../migrations/tenant_0044_expenses.sql")),
    ("tenant_0045_staff", include_str!("../migrations/tenant_0045_staff.sql")),
    ("tenant_0046_report_links", include_str!("../migrations/tenant_0046_report_links.sql")),
    ("tenant_0047_attendance_screen", include_str!("../migrations/tenant_0047_attendance_screen.sql")),
];

pub(crate) async fn run(db: &Db, set: &[(&str, &str)]) -> Result<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS schema_migrations (version TEXT PRIMARY KEY, applied_at BIGINT NOT NULL)").execute(db.pool()).await?;
    for (version, sql) in set {
        let done: Option<String> =
            sqlx::query_scalar(&db.sql("SELECT version FROM schema_migrations WHERE version = ?")).bind(*version).fetch_optional(db.pool()).await?;
        if done.is_some() {
            continue;
        }
        let mut tx = db.pool().begin().await?;
        for stmt in statements(sql) {
            sqlx::query(&stmt).execute(&mut *tx).await?;
        }
        sqlx::query(&db.sql("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")).bind(*version).bind(now_ms()).execute(&mut *tx).await?;
        tx.commit().await?;
        tracing::info!(version, "migration applied");
    }
    Ok(())
}

/// Split a file into statements, dropping `--` comments.
fn statements(sql: &str) -> Vec<String> {
    let cleaned: String = sql.lines().map(|l| l.split("--").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    cleaned.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn splits() {
        let s = super::statements("-- hi\nCREATE TABLE a (x TEXT); -- c\nCREATE INDEX i ON a (x);\n");
        assert_eq!(s.len(), 2);
        assert!(s[0].starts_with("CREATE TABLE a"));
    }
}
