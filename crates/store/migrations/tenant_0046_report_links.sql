-- Links to a lab report that staff share with the patient. They stay on the server they were made on (ClinicFlow online).
CREATE TABLE IF NOT EXISTS report_links (
    token_hash TEXT PRIMARY KEY,
    lab_order_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS report_links_order ON report_links (lab_order_id);
