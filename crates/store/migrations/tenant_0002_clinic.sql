-- Patients, visits, billing, pharmacy.
CREATE TABLE IF NOT EXISTS patients (
    id TEXT PRIMARY KEY,
    mrn TEXT NOT NULL,
    name TEXT NOT NULL,
    phone TEXT,
    age BIGINT,
    sex TEXT,
    flags TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS patients_mrn ON patients (mrn);
CREATE INDEX IF NOT EXISTS patients_phone ON patients (phone);
CREATE INDEX IF NOT EXISTS patients_name ON patients (name);

CREATE TABLE IF NOT EXISTS visits (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    doctor_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    visit_date TEXT NOT NULL,
    token TEXT NOT NULL,
    reason TEXT NOT NULL,
    status TEXT NOT NULL,
    pay_first BIGINT NOT NULL,
    checked_in_at BIGINT NOT NULL,
    finished_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS visits_day ON visits (visit_date, doctor_id);
CREATE INDEX IF NOT EXISTS visits_patient ON visits (patient_id);

-- What the doctor ordered to be billed at reception (consultation, tests, procedures).
CREATE TABLE IF NOT EXISTS visit_charges (
    id TEXT PRIMARY KEY,
    visit_id TEXT NOT NULL,
    service_id TEXT NOT NULL,
    doctor_id TEXT,
    qty BIGINT NOT NULL,
    billed_bill_id TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS visit_charges_visit ON visit_charges (visit_id);

CREATE TABLE IF NOT EXISTS services (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    category TEXT NOT NULL,
    price BIGINT NOT NULL,
    gst_pct BIGINT NOT NULL,
    doctor_share BIGINT NOT NULL,
    active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS credit_accounts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    credit_days BIGINT NOT NULL,
    credit_limit BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS bills (
    id TEXT PRIMARY KEY,
    bill_no TEXT NOT NULL,
    source TEXT NOT NULL,
    patient_id TEXT,
    visit_id TEXT,
    credit_account_id TEXT,
    visit_date TEXT NOT NULL,
    subtotal BIGINT NOT NULL,
    discount BIGINT NOT NULL,
    discount_pct BIGINT NOT NULL,
    gst BIGINT NOT NULL,
    round_off BIGINT NOT NULL,
    total BIGINT NOT NULL,
    paid BIGINT NOT NULL,
    balance BIGINT NOT NULL,
    status TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS bills_no ON bills (bill_no);
CREATE INDEX IF NOT EXISTS bills_patient ON bills (patient_id, status);

CREATE TABLE IF NOT EXISTS bill_lines (
    id TEXT PRIMARY KEY,
    bill_id TEXT NOT NULL,
    name TEXT NOT NULL,
    service_id TEXT,
    medicine_id TEXT,
    batch_id TEXT,
    doctor_id TEXT,
    unit_price BIGINT NOT NULL,
    qty BIGINT NOT NULL,
    gst_pct BIGINT NOT NULL,
    discount BIGINT NOT NULL,
    gst BIGINT NOT NULL,
    total BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS bill_lines_bill ON bill_lines (bill_id);

CREATE TABLE IF NOT EXISTS payments (
    id TEXT PRIMARY KEY,
    receipt_no TEXT NOT NULL,
    patient_id TEXT,
    method TEXT NOT NULL,
    amount BIGINT NOT NULL,
    tendered BIGINT,
    reference TEXT,
    counter TEXT NOT NULL,
    collected_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS payment_allocations (
    id TEXT PRIMARY KEY,
    payment_id TEXT NOT NULL,
    bill_id TEXT NOT NULL,
    amount BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS medicines (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    generic TEXT NOT NULL,
    category TEXT NOT NULL,
    pack_size BIGINT NOT NULL,
    unit TEXT NOT NULL,
    mrp_per_unit BIGINT NOT NULL,
    gst_pct BIGINT NOT NULL,
    schedule TEXT NOT NULL,
    active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS medicines_name ON medicines (name);

CREATE TABLE IF NOT EXISTS batches (
    id TEXT PRIMARY KEY,
    medicine_id TEXT NOT NULL,
    batch_no TEXT NOT NULL,
    expiry TEXT NOT NULL,
    on_hand BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS batches_medicine ON batches (medicine_id, expiry);

-- Every stock change; the only way stock moves.
CREATE TABLE IF NOT EXISTS stock_moves (
    id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL,
    qty BIGINT NOT NULL,
    reason TEXT NOT NULL,
    ref_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS prescriptions (
    id TEXT PRIMARY KEY,
    visit_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    doctor_id TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    dispensed_bill_id TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS prescriptions_status ON prescriptions (status, created_at);

CREATE TABLE IF NOT EXISTS prescription_items (
    id TEXT PRIMARY KEY,
    prescription_id TEXT NOT NULL,
    medicine_id TEXT,
    written_as TEXT NOT NULL,
    dose_morning BIGINT NOT NULL,
    dose_noon BIGINT NOT NULL,
    dose_night BIGINT NOT NULL,
    days BIGINT NOT NULL,
    instructions TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS prescription_items_rx ON prescription_items (prescription_id);
