-- Port step 5b: medical certificates and referral letters (mock-up certificates-referrals.html).
CREATE TABLE IF NOT EXISTS certificates (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT NOT NULL,
    practitioner_id TEXT NOT NULL,     -- who signs it
    certificate_no TEXT NOT NULL,
    type TEXT NOT NULL,                -- sick_leave | fitness | general
    from_date TEXT,
    to_date TEXT,
    diagnosis TEXT,                    -- empty when the patient does not want it shown
    remarks TEXT,
    issued_day TEXT NOT NULL,
    issued_by TEXT,
    cancel_reason TEXT,                -- set = cancelled; it stays listed
    cancelled_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS certificates_no ON certificates (certificate_no);
CREATE INDEX IF NOT EXISTS certificates_patient ON certificates (patient_id, created_at);

CREATE TABLE IF NOT EXISTS referrals (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT NOT NULL,
    from_practitioner_id TEXT NOT NULL,
    to_practitioner_id TEXT,           -- a doctor of this company, else to_external
    to_external TEXT,
    specialty TEXT,
    reason TEXT NOT NULL,
    diagnosis TEXT,
    urgency TEXT NOT NULL,             -- routine | urgent
    status TEXT NOT NULL,              -- sent | seen | cancelled
    issued_day TEXT NOT NULL,
    created_by TEXT,
    cancel_reason TEXT,
    cancelled_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS referrals_patient ON referrals (patient_id, created_at);
CREATE INDEX IF NOT EXISTS referrals_to ON referrals (to_practitioner_id, status);
