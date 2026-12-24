-- Pay first (port step 14b). The rules are organization_settings ('pay_first.<stage>', 'pay_first.<stage>.<clinic>').
-- Here: who let a patient go ahead without paying, and why.
CREATE TABLE IF NOT EXISTS pay_first_waivers (
    id TEXT PRIMARY KEY,
    stage TEXT NOT NULL,
    subject_id TEXT NOT NULL,          -- the encounter, lab order or scan
    clinic_id TEXT NOT NULL,
    patient_id TEXT,
    amount_due BIGINT NOT NULL,
    reason TEXT NOT NULL,
    allowed_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS pay_first_waivers_subject ON pay_first_waivers (subject_id);
