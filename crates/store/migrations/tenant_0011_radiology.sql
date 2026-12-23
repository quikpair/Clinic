-- Port step 6b: radiology (mock-up docs/mockups/radiology.html; today's docs/radiology.md).
-- Times in UTC milliseconds. Prices in paise come from services (RAD-<code>).

-- Scan rooms (an X-ray room, the USG room...). Bookings may not overlap inside one room.
CREATE TABLE IF NOT EXISTS scan_rooms (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    name TEXT NOT NULL,
    modalities TEXT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- The catalog (FHIR ActivityDefinition). modality: xray | ultrasound | ct | mri | mammography.
CREATE TABLE IF NOT EXISTS radiology_services (
    id TEXT PRIMARY KEY,
    service_id TEXT,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    modality TEXT NOT NULL,
    body_site TEXT,
    duration_minutes BIGINT NOT NULL,
    contrast BIGINT NOT NULL,
    preparation TEXT,
    report_template TEXT,
    is_active BIGINT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS radiology_services_code ON radiology_services (code);

-- One per registration or per doctor's visit (FHIR ServiceRequest). status: open | done | cancelled.
CREATE TABLE IF NOT EXISTS scan_orders (
    id TEXT PRIMARY KEY,
    order_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    source TEXT NOT NULL,
    practitioner_id TEXT,
    referring_doctor_id TEXT,
    referring_doctor_name TEXT,
    priority TEXT NOT NULL,
    clinical_notes TEXT,
    status TEXT NOT NULL,
    invoice_id TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS scan_orders_no ON scan_orders (order_no);
CREATE INDEX IF NOT EXISTS scan_orders_patient ON scan_orders (patient_id);

-- One per scan (FHIR ServiceRequest, then Procedure).
-- status: to_book -> booked -> in_progress -> done -> reported; cancelled.
CREATE TABLE IF NOT EXISTS scan_exams (
    id TEXT PRIMARY KEY,
    scan_order_id TEXT NOT NULL,
    radiology_service_id TEXT NOT NULL,
    accession_no TEXT NOT NULL,
    status TEXT NOT NULL,
    room_id TEXT,
    starts_at BIGINT,
    duration_minutes BIGINT NOT NULL,
    started_at BIGINT,
    started_by TEXT,
    done_at BIGINT,
    done_by TEXT,
    notes TEXT,
    cancel_reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS scan_exams_accession ON scan_exams (accession_no);
CREATE INDEX IF NOT EXISTS scan_exams_room ON scan_exams (room_id, starts_at);

-- Reports (FHIR DiagnosticReport). status: draft -> final; amended; superseded. snapshot freezes what was signed.
CREATE TABLE IF NOT EXISTS scan_reports (
    id TEXT PRIMARY KEY,
    scan_exam_id TEXT NOT NULL,
    report_version BIGINT NOT NULL,
    status TEXT NOT NULL,
    findings TEXT,
    impression TEXT,
    advice TEXT,
    urgent BIGINT NOT NULL,
    signed_by TEXT,
    signed_at BIGINT,
    amendment_reason TEXT,
    superseded_by_id TEXT,
    snapshot TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS scan_reports_exam ON scan_reports (scan_exam_id);
