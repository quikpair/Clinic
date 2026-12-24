-- Port step 5c: a doctor's favourite prescriptions, order sets, extra forms in the note, patient consents, opening a
-- record outside one's clinics with a reason, and images on a scan (mock-up docs/mockups/doctor-tools.html).
CREATE TABLE IF NOT EXISTS prescription_favourites (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    items TEXT NOT NULL,               -- JSON list of medicine lines
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS prescription_favourites_user ON prescription_favourites (user_id);
CREATE TABLE IF NOT EXISTS order_sets (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    speciality TEXT,
    items TEXT NOT NULL,               -- JSON list: kind (lab, scan, medicine, advice), name, dose
    is_active BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE TABLE IF NOT EXISTS form_templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    speciality TEXT,
    fields TEXT NOT NULL,              -- JSON list: label, kind (text, number, yes_no, choice), unit, options
    is_active BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
-- The filled form, with its questions, so an old note reads the same after the form changes.
ALTER TABLE clinical_notes ADD COLUMN form TEXT;
CREATE TABLE IF NOT EXISTS patient_consents (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    kind TEXT NOT NULL,                -- visit_messages | offers | record_sharing
    granted BIGINT NOT NULL,
    note TEXT,
    recorded_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS patient_consents_patient ON patient_consents (patient_id, kind, created_at);
CREATE TABLE IF NOT EXISTS record_access_grants (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS record_access_grants_who ON record_access_grants (patient_id, user_id, expires_at);
CREATE TABLE IF NOT EXISTS scan_images (
    id TEXT PRIMARY KEY,
    scan_exam_id TEXT NOT NULL,
    patient_document_id TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS scan_images_exam ON scan_images (scan_exam_id);
