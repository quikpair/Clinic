-- Patients, encounters and queues, clinical prescriptions, billing, pharmacy stock and sales.
-- Names follow today's ClinicFlow schema (FHIR R4 Patient, Encounter, MedicationRequest, MedicationDispense).
-- Money is paise (BIGINT); tax_rate is a whole percent; quantities are whole units.

-- ---------- patient ----------
CREATE TABLE IF NOT EXISTS patients (
    id TEXT PRIMARY KEY,
    mrn TEXT NOT NULL,
    given_name TEXT,
    family_name TEXT,
    -- Today this is a generated column; here the code writes it (no generated columns, same SQL everywhere).
    full_name TEXT NOT NULL,
    name_status TEXT NOT NULL,
    gender TEXT,
    birth_date TEXT,
    birth_date_estimated BIGINT NOT NULL,
    phone TEXT,
    phone_e164 TEXT,
    email TEXT,
    address TEXT,
    preferred_language TEXT NOT NULL,
    -- Short alerts shown on cards ("Diabetic"), JSON array. Full problems live in conditions/allergies.
    flags TEXT NOT NULL,
    status TEXT NOT NULL,
    merged_into_id TEXT,
    registered_clinic_id TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS patients_mrn ON patients (mrn);
CREATE INDEX IF NOT EXISTS patients_phone ON patients (phone_e164);
CREATE INDEX IF NOT EXISTS patients_name ON patients (full_name);

CREATE TABLE IF NOT EXISTS patient_identifiers (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    system TEXT NOT NULL,
    value TEXT NOT NULL,
    is_primary BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS patient_identifiers_key ON patient_identifiers (system, value);

CREATE TABLE IF NOT EXISTS patient_clinics (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    first_visit_at BIGINT,
    last_visit_at BIGINT,
    local_file_no TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS patient_clinics_key ON patient_clinics (patient_id, clinic_id);

-- ---------- encounter and queue ----------
CREATE TABLE IF NOT EXISTS encounters (
    id TEXT PRIMARY KEY,
    encounter_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    department_id TEXT,
    practitioner_id TEXT,
    patient_id TEXT NOT NULL,
    appointment_id TEXT,
    class TEXT NOT NULL,
    type TEXT NOT NULL,
    source TEXT NOT NULL,
    status TEXT NOT NULL,
    priority TEXT NOT NULL,
    visit_date TEXT NOT NULL,
    arrived_at BIGINT,
    started_at BIGINT,
    ended_at BIGINT,
    notes TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS encounters_no ON encounters (encounter_no);
CREATE INDEX IF NOT EXISTS encounters_day ON encounters (visit_date, practitioner_id);
CREATE INDEX IF NOT EXISTS encounters_patient ON encounters (patient_id);

CREATE TABLE IF NOT EXISTS encounter_status_history (
    id TEXT PRIMARY KEY,
    encounter_id TEXT NOT NULL,
    from_status TEXT,
    to_status TEXT NOT NULL,
    actor_user_id TEXT,
    reason TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS encounter_status_history_enc ON encounter_status_history (encounter_id);

-- One queue per (clinic, date, owner). owner_key is written by the code: 'doctor:<practitioner id>'.
CREATE TABLE IF NOT EXISTS queues (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    practitioner_id TEXT,
    department_id TEXT,
    type TEXT NOT NULL,
    date TEXT NOT NULL,
    prefix TEXT NOT NULL,
    status TEXT NOT NULL,
    max_tokens BIGINT,
    last_sequence BIGINT NOT NULL,
    doctor_status TEXT NOT NULL,
    delay_minutes BIGINT,
    status_note TEXT,
    current_token_id TEXT,
    owner_key TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS queues_owner ON queues (clinic_id, date, owner_key);

CREATE TABLE IF NOT EXISTS queue_tokens (
    id TEXT PRIMARY KEY,
    queue_id TEXT NOT NULL,
    encounter_id TEXT,
    appointment_id TEXT,
    patient_id TEXT NOT NULL,
    token_no TEXT NOT NULL,
    sequence BIGINT NOT NULL,
    priority TEXT NOT NULL,
    status TEXT NOT NULL,
    source TEXT NOT NULL,
    issued_at BIGINT NOT NULL,
    called_at BIGINT,
    started_at BIGINT,
    completed_at BIGINT,
    called_count BIGINT NOT NULL,
    called_by TEXT,
    reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS queue_tokens_seq ON queue_tokens (queue_id, sequence);
CREATE INDEX IF NOT EXISTS queue_tokens_encounter ON queue_tokens (encounter_id);

-- ---------- clinical: prescriptions (FHIR MedicationRequest) ----------
CREATE TABLE IF NOT EXISTS prescriptions (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT NOT NULL,
    practitioner_id TEXT,
    prescription_no TEXT,
    status TEXT NOT NULL,
    issued_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS prescriptions_encounter ON prescriptions (encounter_id);
CREATE UNIQUE INDEX IF NOT EXISTS prescriptions_no ON prescriptions (prescription_no);

CREATE TABLE IF NOT EXISTS prescription_items (
    id TEXT PRIMARY KEY,
    prescription_id TEXT NOT NULL,
    -- The clinic's medicine when the doctor picked one; NULL when typed freely ("Written as typed").
    medicine_id TEXT,
    medicine_name TEXT NOT NULL,
    strength TEXT,
    form TEXT,
    route TEXT,
    dose_quantity BIGINT,
    dose_unit TEXT,
    -- Morning-noon-night, e.g. "1-0-1".
    frequency TEXT,
    timing TEXT,
    duration_days BIGINT,
    quantity BIGINT,
    instructions TEXT,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS prescription_items_rx ON prescription_items (prescription_id);

-- ---------- billing ----------
CREATE TABLE IF NOT EXISTS services (
    id TEXT PRIMARY KEY,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    category TEXT NOT NULL,
    module TEXT NOT NULL,
    department_id TEXT,
    duration_minutes BIGINT,
    default_price BIGINT NOT NULL,
    tax_rate BIGINT NOT NULL,
    hsn_sac TEXT,
    -- The line carries the doctor (for fee shares), like a consultation.
    is_practitioner_fee BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS services_code ON services (code);

CREATE TABLE IF NOT EXISTS service_prices (
    id TEXT PRIMARY KEY,
    service_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    price BIGINT NOT NULL,
    tax_rate BIGINT,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS service_prices_key ON service_prices (service_id, clinic_id);

-- pay_later | pay_before, per module and stage (before_check_in, before_sample_collection, before_handover…).
CREATE TABLE IF NOT EXISTS payment_policies (
    id TEXT PRIMARY KEY,
    clinic_id TEXT,
    module TEXT NOT NULL,
    stage TEXT NOT NULL,
    policy TEXT NOT NULL,
    clinic_key TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS payment_policies_key ON payment_policies (clinic_key, module, stage);

CREATE TABLE IF NOT EXISTS credit_accounts (
    id TEXT PRIMARY KEY,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    type TEXT NOT NULL,
    contact_name TEXT,
    phone TEXT,
    email TEXT,
    gstin TEXT,
    address TEXT,
    credit_limit BIGINT NOT NULL,
    credit_days BIGINT NOT NULL,
    notes TEXT,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS credit_accounts_code ON credit_accounts (code);

-- draft → issued → partially_paid → paid, or void / refunded. A draft has no number yet: charges the doctor
-- or reception added wait on the encounter's draft invoice until the counter issues it.
CREATE TABLE IF NOT EXISTS invoices (
    id TEXT PRIMARY KEY,
    invoice_no TEXT,
    clinic_id TEXT NOT NULL,
    patient_id TEXT,
    credit_account_id TEXT,
    source_module TEXT NOT NULL,
    source_type TEXT,
    source_id TEXT,
    encounter_id TEXT,
    visit_date TEXT NOT NULL,
    due_date TEXT,
    status TEXT NOT NULL,
    currency TEXT NOT NULL,
    subtotal BIGINT NOT NULL,
    discount_total BIGINT NOT NULL,
    discount_percent BIGINT NOT NULL,
    tax_total BIGINT NOT NULL,
    rounding BIGINT NOT NULL,
    total BIGINT NOT NULL,
    amount_paid BIGINT NOT NULL,
    amount_refunded BIGINT NOT NULL,
    balance BIGINT NOT NULL,
    discount_reason TEXT,
    notes TEXT,
    issued_at BIGINT,
    voided_at BIGINT,
    void_reason TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS invoices_no ON invoices (invoice_no);
CREATE INDEX IF NOT EXISTS invoices_patient ON invoices (patient_id, status);
CREATE INDEX IF NOT EXISTS invoices_encounter ON invoices (encounter_id, status);
CREATE INDEX IF NOT EXISTS invoices_day ON invoices (visit_date, source_module);

CREATE TABLE IF NOT EXISTS invoice_items (
    id TEXT PRIMARY KEY,
    invoice_id TEXT NOT NULL,
    service_id TEXT,
    medicine_id TEXT,
    batch_id TEXT,
    practitioner_id TEXT,
    health_package_id TEXT,
    description TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    unit_price BIGINT NOT NULL,
    -- Pharmacy MRP already includes GST; services add it on top.
    price_includes_tax BIGINT NOT NULL,
    discount BIGINT NOT NULL,
    tax_rate BIGINT NOT NULL,
    tax_amount BIGINT NOT NULL,
    total BIGINT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS invoice_items_invoice ON invoice_items (invoice_id);

CREATE TABLE IF NOT EXISTS payments (
    id TEXT PRIMARY KEY,
    receipt_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    patient_id TEXT,
    credit_account_id TEXT,
    payment_account_id TEXT,
    payment_method_id TEXT,
    method_code TEXT NOT NULL,
    amount BIGINT NOT NULL,
    amount_refunded BIGINT NOT NULL,
    charge_amount BIGINT NOT NULL,
    -- Cash handed over, to work out change.
    tendered BIGINT,
    reference TEXT,
    status TEXT NOT NULL,
    source_module TEXT NOT NULL,
    collected_by_user_id TEXT,
    collection_point_id TEXT,
    cash_shift_id TEXT,
    notes TEXT,
    paid_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS payments_receipt ON payments (receipt_no);

CREATE TABLE IF NOT EXISTS payment_allocations (
    id TEXT PRIMARY KEY,
    payment_id TEXT NOT NULL,
    invoice_id TEXT NOT NULL,
    amount BIGINT NOT NULL,
    refunded_amount BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS payment_allocations_invoice ON payment_allocations (invoice_id);

-- ---------- pharmacy ----------
CREATE TABLE IF NOT EXISTS medicines (
    id TEXT PRIMARY KEY,
    category_id TEXT,
    manufacturer_id TEXT,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    generic_name TEXT,
    strength TEXT,
    form TEXT NOT NULL,
    pack_size BIGINT NOT NULL,
    unit TEXT NOT NULL,
    hsn_code TEXT,
    tax_rate BIGINT NOT NULL,
    schedule TEXT NOT NULL,
    requires_prescription BIGINT NOT NULL,
    storage TEXT NOT NULL,
    reorder_level BIGINT NOT NULL,
    reorder_quantity BIGINT NOT NULL,
    -- Per unit (one tablet), paise.
    default_mrp BIGINT,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS medicines_code ON medicines (code);
CREATE INDEX IF NOT EXISTS medicines_name ON medicines (name);

CREATE TABLE IF NOT EXISTS warehouses (
    id TEXT PRIMARY KEY,
    clinic_id TEXT,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    type TEXT NOT NULL,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS warehouses_code ON warehouses (code);

CREATE TABLE IF NOT EXISTS inventory_locations (
    id TEXT PRIMARY KEY,
    warehouse_id TEXT NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    is_sellable BIGINT NOT NULL,
    is_default BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS inventory_locations_code ON inventory_locations (warehouse_id, code);

CREATE TABLE IF NOT EXISTS stock_batches (
    id TEXT PRIMARY KEY,
    medicine_id TEXT NOT NULL,
    batch_no TEXT NOT NULL,
    expiry_date TEXT NOT NULL,
    -- Per unit, paise.
    mrp BIGINT NOT NULL,
    purchase_price BIGINT NOT NULL,
    supplier_id TEXT,
    status TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS stock_batches_key ON stock_batches (medicine_id, batch_no, expiry_date);

-- Quantity per location and batch, by bucket. Never below zero (guarded updates; no CHECK so SQL stays portable).
CREATE TABLE IF NOT EXISTS stock (
    id TEXT PRIMARY KEY,
    location_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    qty_available BIGINT NOT NULL,
    qty_reserved BIGINT NOT NULL,
    qty_damaged BIGINT NOT NULL,
    qty_quarantine BIGINT NOT NULL,
    qty_in_transit BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS stock_key ON stock (location_id, batch_id);
CREATE INDEX IF NOT EXISTS stock_medicine ON stock (medicine_id);

-- Every stock change; the only way stock moves. type: opening_stock, purchase_receipt, sale, dispense, …
CREATE TABLE IF NOT EXISTS stock_movements (
    id TEXT PRIMARY KEY,
    location_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    type TEXT NOT NULL,
    bucket TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    balance_after BIGINT NOT NULL,
    reference_type TEXT,
    reference_id TEXT,
    reason TEXT,
    user_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS stock_movements_batch ON stock_movements (batch_id, created_at);

-- Dispensing a prescription: pending → reserved → dispensed, or cancelled.
CREATE TABLE IF NOT EXISTS pharmacy_orders (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    prescription_id TEXT NOT NULL,
    location_id TEXT,
    status TEXT NOT NULL,
    cancel_reason TEXT,
    dispensed_at BIGINT,
    dispensed_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS pharmacy_orders_rx ON pharmacy_orders (prescription_id);
CREATE INDEX IF NOT EXISTS pharmacy_orders_status ON pharmacy_orders (status, created_at);

CREATE TABLE IF NOT EXISTS pharmacy_order_items (
    id TEXT PRIMARY KEY,
    pharmacy_order_id TEXT NOT NULL,
    prescription_item_id TEXT,
    medicine_id TEXT,
    display TEXT NOT NULL,
    directions TEXT,
    quantity BIGINT NOT NULL,
    dispensed_quantity BIGINT NOT NULL,
    status TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS pharmacy_order_items_order ON pharmacy_order_items (pharmacy_order_id);

CREATE TABLE IF NOT EXISTS medication_dispenses (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    pharmacy_order_item_id TEXT,
    sale_id TEXT,
    medicine_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    unit_price BIGINT NOT NULL,
    dispensed_by TEXT,
    dispensed_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

-- Counter sale (with or without a prescription).
CREATE TABLE IF NOT EXISTS sales (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    location_id TEXT NOT NULL,
    patient_id TEXT,
    sale_no TEXT NOT NULL,
    customer_name TEXT,
    customer_phone TEXT,
    prescriber_name TEXT,
    prescription_id TEXT,
    status TEXT NOT NULL,
    subtotal BIGINT NOT NULL,
    tax_total BIGINT NOT NULL,
    total BIGINT NOT NULL,
    invoice_id TEXT,
    sold_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS sales_no ON sales (sale_no);

CREATE TABLE IF NOT EXISTS sale_items (
    id TEXT PRIMARY KEY,
    sale_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    returned_quantity BIGINT NOT NULL,
    unit_price BIGINT NOT NULL,
    tax_rate BIGINT NOT NULL,
    line_total BIGINT NOT NULL,
    override_reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS sale_items_sale ON sale_items (sale_id);
