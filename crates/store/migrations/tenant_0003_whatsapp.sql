-- WhatsApp (doc 16): business accounts, numbers (incl. coexistence), conversations, messages.
CREATE TABLE IF NOT EXISTS wa_accounts (
    id TEXT PRIMARY KEY,
    waba_id TEXT NOT NULL,
    business_id TEXT,
    name TEXT,
    -- Business token, sealed. Never returned by the API, never logged.
    access_token_sealed TEXT NOT NULL,
    status TEXT NOT NULL,
    connected_via TEXT NOT NULL,
    subscribed_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS wa_accounts_waba ON wa_accounts (waba_id);

CREATE TABLE IF NOT EXISTS wa_numbers (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    phone_number_id TEXT NOT NULL,
    display_phone_number TEXT NOT NULL,
    verified_name TEXT,
    quality_rating TEXT,
    status TEXT NOT NULL,
    active BIGINT NOT NULL,
    onboarding_type TEXT NOT NULL,
    bot_scope TEXT NOT NULL,
    clinic_id TEXT,
    contacts_sync_requested_at BIGINT,
    history_sync_requested_at BIGINT,
    contacts_synced_at BIGINT,
    history_synced_at BIGINT,
    last_app_echo_at BIGINT,
    sync_error TEXT,
    connected_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS wa_numbers_pn ON wa_numbers (phone_number_id);

CREATE TABLE IF NOT EXISTS wa_conversations (
    id TEXT PRIMARY KEY,
    number_id TEXT NOT NULL,
    wa_id TEXT NOT NULL,
    contact_name TEXT,
    patient_id TEXT,
    state TEXT NOT NULL,
    assigned_to TEXT,
    bot_paused_until BIGINT,
    last_message_at BIGINT,
    last_inbound_at BIGINT,
    last_message_preview TEXT,
    unread BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS wa_conversations_key ON wa_conversations (number_id, wa_id);
CREATE INDEX IF NOT EXISTS wa_conversations_recent ON wa_conversations (state, last_message_at);

CREATE TABLE IF NOT EXISTS wa_messages (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL,
    direction TEXT NOT NULL,
    -- bot | staff (ClinicFlow inbox) | business_app (typed on the phone) | history | patient
    source TEXT NOT NULL,
    wamid TEXT,
    kind TEXT NOT NULL,
    body TEXT,
    payload TEXT NOT NULL,
    status TEXT NOT NULL,
    error TEXT,
    sent_by TEXT,
    created_at BIGINT NOT NULL,
    status_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS wa_messages_wamid ON wa_messages (wamid);
CREATE INDEX IF NOT EXISTS wa_messages_conv ON wa_messages (conversation_id, created_at);
