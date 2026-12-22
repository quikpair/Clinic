-- WhatsApp (doc 16), today's tables: business accounts, phone numbers (incl. coexistence), conversations, messages.
CREATE TABLE IF NOT EXISTS whatsapp_business_accounts (
    id TEXT PRIMARY KEY,
    waba_id TEXT NOT NULL,
    business_id TEXT,
    name TEXT,
    -- Business token, sealed. Never returned by the API, never logged.
    access_token_sealed TEXT NOT NULL,
    provider TEXT NOT NULL,
    status TEXT NOT NULL,
    connected_via TEXT NOT NULL,
    subscribed_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS whatsapp_business_accounts_waba ON whatsapp_business_accounts (waba_id);

CREATE TABLE IF NOT EXISTS whatsapp_phone_numbers (
    id TEXT PRIMARY KEY,
    whatsapp_business_account_id TEXT NOT NULL,
    phone_number_id TEXT NOT NULL,
    display_phone_number TEXT NOT NULL,
    verified_name TEXT,
    quality_rating TEXT,
    status TEXT NOT NULL,
    is_active BIGINT NOT NULL,
    onboarding_type TEXT NOT NULL,
    bot_scope TEXT NOT NULL,
    clinic_id TEXT,
    contacts_sync_requested_at BIGINT,
    history_sync_requested_at BIGINT,
    contacts_synced_at BIGINT,
    history_synced_at BIGINT,
    last_app_echo_at BIGINT,
    last_webhook_at BIGINT,
    sync_error TEXT,
    connected_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS whatsapp_phone_numbers_pn ON whatsapp_phone_numbers (phone_number_id);

CREATE TABLE IF NOT EXISTS whatsapp_conversations (
    id TEXT PRIMARY KEY,
    whatsapp_phone_number_id TEXT NOT NULL,
    wa_id TEXT NOT NULL,
    contact_name TEXT,
    clinic_id TEXT,
    patient_id TEXT,
    state TEXT NOT NULL,
    assigned_user_id TEXT,
    bot_paused_until BIGINT,
    last_message_at BIGINT,
    last_inbound_at BIGINT,
    last_message_preview TEXT,
    unread BIGINT NOT NULL,
    handoff_at BIGINT,
    resolved_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS whatsapp_conversations_key ON whatsapp_conversations (whatsapp_phone_number_id, wa_id);
CREATE INDEX IF NOT EXISTS whatsapp_conversations_recent ON whatsapp_conversations (state, last_message_at);

CREATE TABLE IF NOT EXISTS whatsapp_messages (
    id TEXT PRIMARY KEY,
    whatsapp_conversation_id TEXT NOT NULL,
    direction TEXT NOT NULL,
    -- bot | staff (ClinicFlow inbox) | business_app (typed on the phone) | history | patient
    source TEXT NOT NULL,
    wamid TEXT,
    type TEXT NOT NULL,
    body TEXT,
    payload TEXT NOT NULL,
    template_name TEXT,
    event_type TEXT,
    status TEXT NOT NULL,
    error TEXT,
    sent_by_user_id TEXT,
    created_at BIGINT NOT NULL,
    status_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS whatsapp_messages_wamid ON whatsapp_messages (wamid);
CREATE INDEX IF NOT EXISTS whatsapp_messages_conv ON whatsapp_messages (whatsapp_conversation_id, created_at);
