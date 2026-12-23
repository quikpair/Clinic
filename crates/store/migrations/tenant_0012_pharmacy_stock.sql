-- Port step 7a: pharmacy stock back office (mock-up docs/mockups/pharmacy-stock.html; today's docs/pharmacy.md).
-- Money in paise. Stock quantities in units (a tablet, a bottle).

CREATE TABLE IF NOT EXISTS suppliers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    gstin TEXT,
    phone TEXT,
    address TEXT,
    is_active BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- The supplier's running account. amount: + raises what we owe (a bill), - lowers it (a payment, a return).
-- kind: bill | payment | return.
CREATE TABLE IF NOT EXISTS supplier_ledger_entries (
    id TEXT PRIMARY KEY,
    supplier_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    reference_id TEXT,
    reference_no TEXT,
    amount BIGINT NOT NULL,
    method TEXT,
    notes TEXT,
    entry_date TEXT NOT NULL,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS supplier_ledger_supplier ON supplier_ledger_entries (supplier_id);

-- Goods received from a supplier's bill (today's goods receipt, with the supplier invoice on it).
CREATE TABLE IF NOT EXISTS goods_receipts (
    id TEXT PRIMARY KEY,
    receipt_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    location_id TEXT NOT NULL,
    supplier_id TEXT NOT NULL,
    bill_no TEXT NOT NULL,
    bill_date TEXT NOT NULL,
    subtotal BIGINT NOT NULL,
    tax_total BIGINT NOT NULL,
    total BIGINT NOT NULL,
    received_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS goods_receipts_no ON goods_receipts (receipt_no);

CREATE TABLE IF NOT EXISTS goods_receipt_items (
    id TEXT PRIMARY KEY,
    goods_receipt_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    packs BIGINT NOT NULL,
    free_packs BIGINT NOT NULL,
    units BIGINT NOT NULL,
    cost_per_pack BIGINT NOT NULL,
    mrp_per_pack BIGINT NOT NULL,
    tax_rate BIGINT NOT NULL,
    line_total BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
