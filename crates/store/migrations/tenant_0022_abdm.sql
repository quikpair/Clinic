-- Port step 9f: ABDM, today's abdm_* tables. The connection, link tokens and activity stay on the server that talks to
-- ABDM. Visits offered to a patient's ABHA and the consents they gave are part of the patient's record.
CREATE TABLE IF NOT EXISTS abdm_connection (
    id TEXT PRIMARY KEY,               -- 'abdm'
    environment TEXT NOT NULL,         -- sandbox | production
    client_id TEXT NOT NULL,
    secret_sealed TEXT NOT NULL,
    hip_id TEXT,
    facilities TEXT NOT NULL,          -- JSON: clinic id to its HFR facility id
    status TEXT NOT NULL,              -- configured | verified | failed
    last_error TEXT,
    verified_at BIGINT,
    changed_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS abdm_link_tokens (
    id TEXT PRIMARY KEY,
    abha_address TEXT NOT NULL,
    hip_id TEXT NOT NULL,
    request_id TEXT,
    requested_at BIGINT NOT NULL,
    token_sealed TEXT,
    received_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS abdm_link_tokens_key ON abdm_link_tokens (abha_address, hip_id);
CREATE TABLE IF NOT EXISTS abdm_log (
    id TEXT PRIMARY KEY,
    direction TEXT NOT NULL,           -- in | out
    operation TEXT NOT NULL,
    request_id TEXT,
    ok BIGINT NOT NULL,
    detail TEXT,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS abdm_log_created ON abdm_log (created_at);
CREATE TABLE IF NOT EXISTS abdm_care_contexts (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    encounter_id TEXT NOT NULL,
    reference TEXT NOT NULL,
    display TEXT NOT NULL,
    abha_address TEXT NOT NULL,
    status TEXT NOT NULL,              -- pending | sent | linked | failed | removed
    attempts BIGINT NOT NULL,
    tried_at BIGINT,
    request_id TEXT,
    last_error TEXT,
    linked_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS abdm_care_contexts_visit ON abdm_care_contexts (encounter_id);
CREATE INDEX IF NOT EXISTS abdm_care_contexts_patient ON abdm_care_contexts (patient_id);
CREATE INDEX IF NOT EXISTS abdm_care_contexts_status ON abdm_care_contexts (status);
CREATE TABLE IF NOT EXISTS abdm_consents (
    id TEXT PRIMARY KEY,
    consent_id TEXT NOT NULL,
    patient_id TEXT,
    abha_address TEXT,
    purpose TEXT,
    requester TEXT,
    hi_types TEXT NOT NULL,            -- JSON list
    care_contexts TEXT NOT NULL,       -- JSON list of references
    status TEXT NOT NULL,              -- GRANTED | REVOKED | EXPIRED | DENIED
    date_from BIGINT,
    date_to BIGINT,
    erase_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS abdm_consents_key ON abdm_consents (consent_id);
CREATE INDEX IF NOT EXISTS abdm_consents_patient ON abdm_consents (patient_id);
