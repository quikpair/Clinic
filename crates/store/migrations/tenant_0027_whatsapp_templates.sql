-- Port step 8d: what Meta says about each message template of a connected account, so staff see what is approved and
-- the worker knows which templates carry a link.
CREATE TABLE IF NOT EXISTS whatsapp_templates (
    id TEXT PRIMARY KEY,
    waba_id TEXT NOT NULL,
    meta_id TEXT NOT NULL,
    name TEXT NOT NULL,
    language TEXT NOT NULL,
    category TEXT NOT NULL,
    status TEXT NOT NULL,              -- as Meta says it: APPROVED | PENDING | REJECTED | PAUSED | DISABLED ...
    reason TEXT,                       -- why it was rejected
    link TEXT,                         -- what goes in the template's link button; empty = no such button
    checked_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS whatsapp_templates_name ON whatsapp_templates (waba_id, name);
