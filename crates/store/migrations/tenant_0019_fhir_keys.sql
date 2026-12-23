-- Port step 9c: access keys for other systems reading records as FHIR. Only the key's hash is kept. Not synced: a key
-- works on the server it was made on.
CREATE TABLE IF NOT EXISTS fhir_keys (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    key_hash TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    last_used_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS fhir_keys_hash ON fhir_keys (key_hash);
