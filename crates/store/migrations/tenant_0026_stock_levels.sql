-- Port step 7h: a clinic's own reorder level for a medicine, and how far to fill it up. Without a row the medicine's own level counts.
CREATE TABLE IF NOT EXISTS stock_levels (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    reorder_level BIGINT NOT NULL,     -- units
    refill_to BIGINT,                  -- units; empty = twice the level
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS stock_levels_clinic ON stock_levels (clinic_id, medicine_id);
