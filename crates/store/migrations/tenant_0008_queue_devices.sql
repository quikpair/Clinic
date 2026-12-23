-- Port step 4: queue actions, TV displays and kiosks (mock-up docs/mockups/queue-tv-kiosk.html).

-- "Not here" moves a called token to the end of the line once: it waits again from this time.
ALTER TABLE queue_tokens ADD COLUMN requeued_at BIGINT;

-- TVs and kiosks, paired once with a 6-digit code. type: tv | kiosk. status: pending | active | revoked.
-- settings: JSON {"doctors": [practitioner ids]} (TV: which doctors to show; empty = all at the clinic).
CREATE TABLE IF NOT EXISTS devices (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    type TEXT NOT NULL,
    name TEXT NOT NULL,
    settings TEXT,
    status TEXT NOT NULL,
    pairing_code_hash TEXT,
    pairing_expires_at BIGINT,
    token_hash TEXT,
    paired_at BIGINT,
    last_seen_at BIGINT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS devices_clinic ON devices (clinic_id);
