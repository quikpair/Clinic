-- File storage accounts (doc 04 §2, port step 9d). tenant_id NULL: used by every company; set: that company's own,
-- used before the shared ones. The secret is sealed. Every document row remembers its account, so changing the order
-- or switching one off only affects new files.
CREATE TABLE IF NOT EXISTS storage_accounts (
    id TEXT PRIMARY KEY,
    tenant_id TEXT,
    label TEXT NOT NULL,
    endpoint TEXT NOT NULL,
    region TEXT NOT NULL,
    bucket TEXT NOT NULL,
    prefix TEXT NOT NULL,
    key_id TEXT NOT NULL,
    secret_sealed TEXT NOT NULL,
    priority BIGINT NOT NULL,
    cap_bytes BIGINT,
    used_bytes BIGINT NOT NULL,
    is_on BIGINT NOT NULL,
    last_error TEXT,
    failed_at BIGINT,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS storage_accounts_order ON storage_accounts (tenant_id, priority);
