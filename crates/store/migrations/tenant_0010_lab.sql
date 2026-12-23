-- Port step 6a: laboratory (mock-up docs/mockups/laboratory.html; today's docs/laboratory.md).
-- Numbers (results, ranges, critical limits) are in thousandths: 7.9 -> 7900. Prices in paise come from services.

-- Report sections: Haematology, Biochemistry...
CREATE TABLE IF NOT EXISTS lab_test_categories (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
-- The catalog (FHIR ActivityDefinition / ObservationDefinition). result_type: numeric | select | text; options: JSON list for select.
-- service_id is the billing service (LAB-<code>) that holds the price.
CREATE TABLE IF NOT EXISTS lab_tests (
    id TEXT PRIMARY KEY,
    category_id TEXT,
    service_id TEXT,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    loinc TEXT,
    specimen_type TEXT NOT NULL,
    container TEXT,
    result_type TEXT NOT NULL,
    options TEXT,
    unit TEXT,
    decimals BIGINT NOT NULL,
    critical_low BIGINT,
    critical_high BIGINT,
    tat_hours BIGINT NOT NULL,
    is_panel BIGINT NOT NULL,
    is_orderable BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS lab_tests_code ON lab_tests (code);

-- Reference ranges by sex (any | male | female) and age in days; numeric low/high or an expected text.
CREATE TABLE IF NOT EXISTS lab_test_ranges (
    id TEXT PRIMARY KEY,
    lab_test_id TEXT NOT NULL,
    sex TEXT NOT NULL,
    age_min_days BIGINT,
    age_max_days BIGINT,
    low BIGINT,
    high BIGINT,
    text TEXT,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS lab_test_ranges_test ON lab_test_ranges (lab_test_id);

-- Which tests a panel (CBC, lipid profile...) is made of, in print order.
CREATE TABLE IF NOT EXISTS lab_panel_components (
    id TEXT PRIMARY KEY,
    panel_id TEXT NOT NULL,
    component_id TEXT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS lab_panel_components_panel ON lab_panel_components (panel_id);

-- Outside doctors who send patients (lab and radiology). commission_type: percent (value in hundredths of a percent) | fixed (paise per test).
CREATE TABLE IF NOT EXISTS referring_doctors (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    qualification TEXT,
    hospital TEXT,
    phone TEXT,
    commission_type TEXT NOT NULL,
    commission_value BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
-- One order per visit or walk-in (FHIR ServiceRequest). source: doctor | walk_in. priority: routine | urgent.
-- status: registered -> collected -> in_process -> to_verify -> verified -> reported (or cancelled).
CREATE TABLE IF NOT EXISTS lab_orders (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    order_no TEXT NOT NULL,
    source TEXT NOT NULL,
    requester_practitioner_id TEXT,
    referring_doctor_id TEXT,
    referring_doctor_name TEXT,
    priority TEXT NOT NULL,
    status TEXT NOT NULL,
    clinical_notes TEXT,
    invoice_id TEXT,
    cancel_reason TEXT,
    registered_by TEXT,
    registered_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS lab_orders_no ON lab_orders (order_no);
CREATE INDEX IF NOT EXISTS lab_orders_status ON lab_orders (status, created_at);
CREATE INDEX IF NOT EXISTS lab_orders_patient ON lab_orders (patient_id);
CREATE INDEX IF NOT EXISTS lab_orders_encounter ON lab_orders (encounter_id);

-- One per specimen type + container in an order (FHIR Specimen). The accession number is also the barcode. status: collected | rejected.
CREATE TABLE IF NOT EXISTS specimens (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    lab_order_id TEXT NOT NULL,
    accession_no TEXT NOT NULL,
    specimen_type TEXT NOT NULL,
    container TEXT,
    status TEXT NOT NULL,
    collected_at BIGINT NOT NULL,
    collected_by TEXT,
    rejected_at BIGINT,
    rejection_reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS specimens_accession ON specimens (accession_no);
CREATE INDEX IF NOT EXISTS specimens_order ON specimens (lab_order_id);

-- One per ordered test or panel. status: pending | collected | cancelled.
CREATE TABLE IF NOT EXISTS lab_order_items (
    id TEXT PRIMARY KEY,
    lab_order_id TEXT NOT NULL,
    lab_test_id TEXT NOT NULL,
    specimen_id TEXT,
    display TEXT NOT NULL,
    status TEXT NOT NULL,
    price BIGINT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS lab_order_items_order ON lab_order_items (lab_order_id);

-- One per test or panel component (FHIR Observation, category laboratory). status: entered | verified. Verified values change only by Amend.
CREATE TABLE IF NOT EXISTS lab_results (
    id TEXT PRIMARY KEY,
    lab_order_id TEXT NOT NULL,
    lab_order_item_id TEXT NOT NULL,
    lab_test_id TEXT NOT NULL,
    value_milli BIGINT,
    value_text TEXT,
    unit TEXT,
    ref_low BIGINT,
    ref_high BIGINT,
    ref_text TEXT,
    flag TEXT,
    comment TEXT,
    status TEXT NOT NULL,
    entered_by TEXT,
    entered_at BIGINT,
    verified_by TEXT,
    verified_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS lab_results_item_test ON lab_results (lab_order_item_id, lab_test_id);
CREATE INDEX IF NOT EXISTS lab_results_order ON lab_results (lab_order_id);

-- The released report (FHIR DiagnosticReport): what was printed is frozen in snapshot. status: final | amended | superseded.
CREATE TABLE IF NOT EXISTS lab_reports (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    lab_order_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    report_version BIGINT NOT NULL,
    status TEXT NOT NULL,
    conclusion TEXT,
    snapshot TEXT NOT NULL,
    amendment_reason TEXT,
    superseded_by_id TEXT,
    released_at BIGINT NOT NULL,
    released_by TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS lab_reports_version ON lab_reports (lab_order_id, report_version);
