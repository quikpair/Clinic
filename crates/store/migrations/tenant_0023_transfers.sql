-- Port step 7f: stock moved between the company's clinics (mock-up stock-transfers.html).
-- What is on the way is kept here, not on the sender's stock row: receiving must not write another clinic's stock,
-- because sync copies whole rows and the newer one wins.

CREATE TABLE IF NOT EXISTS stock_transfers (
    id TEXT PRIMARY KEY,
    transfer_no TEXT NOT NULL,
    from_clinic_id TEXT NOT NULL,
    to_clinic_id TEXT NOT NULL,
    status TEXT NOT NULL,              -- requested | approved | sent | received | cancelled
    notes TEXT,
    requested_by TEXT NOT NULL,
    approved_by TEXT,
    approved_at BIGINT,
    sent_by TEXT,
    sent_at BIGINT,
    received_by TEXT,
    received_at BIGINT,
    short_reason TEXT,                 -- when fewer came than were sent
    cancel_reason TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS stock_transfers_no ON stock_transfers (transfer_no);
CREATE INDEX IF NOT EXISTS stock_transfers_status ON stock_transfers (status, created_at);

-- What was asked for, in units.
CREATE TABLE IF NOT EXISTS stock_transfer_items (
    id TEXT PRIMARY KEY,
    transfer_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS stock_transfer_items_transfer ON stock_transfer_items (transfer_id);

-- What was sent and what came, by batch.
CREATE TABLE IF NOT EXISTS stock_transfer_batches (
    id TEXT PRIMARY KEY,
    transfer_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    sent BIGINT NOT NULL,
    received BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS stock_transfer_batches_transfer ON stock_transfer_batches (transfer_id);
