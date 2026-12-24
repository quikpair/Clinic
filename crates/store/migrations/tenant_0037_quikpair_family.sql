-- WhatsApp through Quikpair (port step 15): the endpoint made there and the secret it signs with (sealed).
ALTER TABLE whatsapp_business_accounts ADD COLUMN webhook_endpoint_id TEXT;
ALTER TABLE whatsapp_business_accounts ADD COLUMN webhook_secret_sealed TEXT;

-- Families sharing one phone: a name for the number ("Khan family"). Who belongs to it is every patient on the number.
CREATE TABLE IF NOT EXISTS contact_groups (
    id TEXT PRIMARY KEY,
    phone_e164 TEXT NOT NULL,
    label TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS contact_groups_phone ON contact_groups (phone_e164);
