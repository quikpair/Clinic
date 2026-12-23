-- Port step 8a: messages to patients (today's notification engine, WhatsApp channel). One row per message tried,
-- unique per event and subject so a retried event never sends twice.
CREATE TABLE IF NOT EXISTS patient_messages (
    id TEXT PRIMARY KEY,
    event TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    clinic_id TEXT,
    channel TEXT NOT NULL,             -- whatsapp
    to_phone TEXT,
    detail TEXT NOT NULL,
    dedupe_key TEXT NOT NULL,
    status TEXT NOT NULL,              -- queued | sent | failed | skipped
    error TEXT,
    created_at BIGINT NOT NULL,
    sent_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS patient_messages_key ON patient_messages (dedupe_key);
CREATE INDEX IF NOT EXISTS patient_messages_patient ON patient_messages (patient_id, created_at);
CREATE INDEX IF NOT EXISTS patient_messages_created ON patient_messages (created_at);
