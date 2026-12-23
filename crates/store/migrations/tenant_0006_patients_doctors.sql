-- Port step 2 (mock-up docs/mockups/patients-doctors.html): patients' contacts, family, documents and merges;
-- doctors' hours, time off and requests. Same tables and columns as today's ClinicFlow, plus the sync columns.
-- Dates and times are text: dates YYYY-MM-DD, times HH:MM, moments YYYY-MM-DDTHH:MM in clinic time.

CREATE TABLE IF NOT EXISTS patient_contacts (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    type TEXT NOT NULL,
    value TEXT NOT NULL,
    value_e164 TEXT,
    label TEXT,
    is_primary BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS patient_contacts_patient ON patient_contacts (patient_id);
CREATE INDEX IF NOT EXISTS patient_contacts_phone ON patient_contacts (value_e164);

-- related_patient_id for a patient; related_name / related_phone for someone who is not (FHIR RelatedPerson).
CREATE TABLE IF NOT EXISTS patient_relationships (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    related_patient_id TEXT,
    related_name TEXT,
    related_phone TEXT,
    related_phone_e164 TEXT,
    relationship TEXT NOT NULL,
    shares_phone BIGINT NOT NULL,
    is_emergency_contact BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS patient_relationships_patient ON patient_relationships (patient_id);
CREATE INDEX IF NOT EXISTS patient_relationships_related ON patient_relationships (related_patient_id);

-- A stored file. `disk` local = the data folder of the server that received it (`node` says which).
CREATE TABLE IF NOT EXISTS documents (
    id TEXT PRIMARY KEY,
    clinic_id TEXT,
    disk TEXT NOT NULL,
    node TEXT NOT NULL,
    path TEXT NOT NULL,
    original_name TEXT NOT NULL,
    mime TEXT NOT NULL,
    size BIGINT NOT NULL,
    checksum TEXT NOT NULL,
    classification TEXT NOT NULL,
    uploaded_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

CREATE TABLE IF NOT EXISTS patient_documents (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    document_id TEXT NOT NULL,
    category TEXT NOT NULL,
    title TEXT NOT NULL,
    document_date TEXT,
    encounter_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS patient_documents_patient ON patient_documents (patient_id, created_at);

CREATE TABLE IF NOT EXISTS patient_merges (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    performed_by TEXT,
    reason TEXT NOT NULL,
    conflict_resolution TEXT,
    affected_counts TEXT NOT NULL,
    reversed_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- Who opened or changed a patient's record (the record's "Who opened" tab).
CREATE TABLE IF NOT EXISTS patient_access_log (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    user_id TEXT,
    action TEXT NOT NULL,
    detail TEXT,
    at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS patient_access_log_patient ON patient_access_log (patient_id, at);

-- weekday: ISO 1 = Monday … 7 = Sunday. booking_mode: slot | token.
CREATE TABLE IF NOT EXISTS practitioner_schedules (
    id TEXT PRIMARY KEY,
    practitioner_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    weekday BIGINT NOT NULL,
    start_time TEXT NOT NULL,
    end_time TEXT NOT NULL,
    slot_minutes BIGINT NOT NULL,
    capacity_per_slot BIGINT NOT NULL,
    max_bookings BIGINT,
    booking_mode TEXT NOT NULL,
    effective_from TEXT,
    effective_to TEXT,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS practitioner_schedules_day ON practitioner_schedules (practitioner_id, clinic_id, weekday);

-- type: leave | blocked | extra. clinic_id NULL = all clinics.
CREATE TABLE IF NOT EXISTS schedule_exceptions (
    id TEXT PRIMARY KEY,
    practitioner_id TEXT NOT NULL,
    clinic_id TEXT,
    type TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    slot_minutes BIGINT,
    capacity_per_slot BIGINT,
    reason TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS schedule_exceptions_when ON schedule_exceptions (practitioner_id, starts_at, ends_at);

-- status: pending | approved | rejected | cancelled.
CREATE TABLE IF NOT EXISTS time_off_requests (
    id TEXT PRIMARY KEY,
    practitioner_id TEXT NOT NULL,
    clinic_id TEXT,
    type TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    reason TEXT,
    status TEXT NOT NULL,
    requested_by TEXT,
    decided_by TEXT,
    decided_at BIGINT,
    decision_note TEXT,
    schedule_exception_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS time_off_requests_status ON time_off_requests (status, starts_at);
