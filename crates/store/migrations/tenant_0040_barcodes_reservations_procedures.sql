-- Pharmacy: barcodes on packs, and stock kept aside for a prescription. Doctor: procedures done in a visit.
CREATE TABLE IF NOT EXISTS medicine_barcodes (
    id TEXT PRIMARY KEY,
    medicine_id TEXT NOT NULL,
    barcode TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS medicine_barcodes_barcode ON medicine_barcodes (barcode);
CREATE INDEX IF NOT EXISTS medicine_barcodes_medicine ON medicine_barcodes (medicine_id);

-- The units themselves are in stock.qty_reserved, moved there and back by stock_movements.
CREATE TABLE IF NOT EXISTS stock_reservations (
    id TEXT PRIMARY KEY,
    pharmacy_order_id TEXT NOT NULL,
    location_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    status TEXT NOT NULL,              -- active | released | consumed
    expires_at BIGINT NOT NULL,
    held_by_device TEXT NOT NULL,      -- only this device puts it back by itself, so it is never put back twice
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS stock_reservations_order ON stock_reservations (pharmacy_order_id);
CREATE INDEX IF NOT EXISTS stock_reservations_status ON stock_reservations (status, expires_at);

-- FHIR Procedure.
CREATE TABLE IF NOT EXISTS procedures (
    id TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL,
    encounter_id TEXT,
    code TEXT,
    text TEXT NOT NULL,
    status TEXT NOT NULL,              -- completed
    note TEXT,
    performed_at BIGINT NOT NULL,
    performer_user_id TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS procedures_patient ON procedures (patient_id);
CREATE INDEX IF NOT EXISTS procedures_encounter ON procedures (encounter_id);
