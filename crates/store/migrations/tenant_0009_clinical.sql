-- Port step 5: nurse vitals and the doctor's consultation (mock-up docs/mockups/vitals-consultation.html).

-- Vital signs (FHIR Observation, category vital-signs). Values in tenths (37.5 -> 375), never floating point.
CREATE TABLE IF NOT EXISTS observations (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    category TEXT NOT NULL,
    code TEXT NOT NULL,
    loinc TEXT,
    value_tenths BIGINT,
    unit TEXT,
    interpretation TEXT,
    status TEXT NOT NULL,
    effective_at BIGINT NOT NULL,
    performer_user_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS observations_encounter ON observations (encounter_id);
CREATE INDEX IF NOT EXISTS observations_patient ON observations (patient_id, effective_at);

-- The doctor's note for a visit. status: draft | final | superseded. A final note is never changed: Amend adds the
-- next version (final) and marks the old one superseded.
CREATE TABLE IF NOT EXISTS clinical_notes (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT NOT NULL,
    practitioner_id TEXT,
    author_user_id TEXT,
    chief_complaint TEXT,
    history TEXT,
    examination TEXT,
    assessment TEXT,
    plan TEXT,
    advice TEXT,
    status TEXT NOT NULL,
    note_version BIGINT NOT NULL,
    supersedes_id TEXT,
    amendment_reason TEXT,
    finalized_by TEXT,
    finalized_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS clinical_notes_version ON clinical_notes (encounter_id, note_version);

-- Diagnoses (encounter-diagnosis) and long-term problems (problem-list-item). FHIR Condition.
CREATE TABLE IF NOT EXISTS conditions (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    code TEXT,
    code_system TEXT,
    text TEXT NOT NULL,
    category TEXT NOT NULL,
    clinical_status TEXT NOT NULL,
    is_primary BIGINT NOT NULL,
    recorder_user_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS conditions_patient ON conditions (patient_id);

-- FHIR AllergyIntolerance. category: medication | food | environment | other.
CREATE TABLE IF NOT EXISTS allergies (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    allergen TEXT NOT NULL,
    category TEXT NOT NULL,
    reaction TEXT,
    criticality TEXT NOT NULL,
    clinical_status TEXT NOT NULL,
    recorder_user_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS allergies_patient ON allergies (patient_id);

-- "Come back in a week". status: pending | booked | done | cancelled.
CREATE TABLE IF NOT EXISTS follow_ups (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    practitioner_id TEXT,
    due_date TEXT NOT NULL,
    reason TEXT,
    status TEXT NOT NULL,
    appointment_id TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS follow_ups_due ON follow_ups (due_date, status);

-- The doctor ticked "No known allergies" (1); 0 = not asked yet. Recorded allergies win over the tick.
ALTER TABLE patients ADD COLUMN no_known_allergies BIGINT NOT NULL DEFAULT 0;
