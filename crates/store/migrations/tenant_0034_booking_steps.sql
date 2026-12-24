-- Booking steps (port step 13): what patients are asked when booking online or on WhatsApp, paying in advance,
-- and the same steps as a form inside WhatsApp.

-- One row for the company (clinic_id NULL) and one for each clinic with its own steps.
CREATE TABLE IF NOT EXISTS booking_forms (
    id TEXT PRIMARY KEY,
    clinic_id TEXT,
    draft TEXT NOT NULL,               -- JSON {blocks, confirmation}
    published_version_id TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- What was published stays as it was, so a form a patient has open keeps its questions.
CREATE TABLE IF NOT EXISTS booking_form_versions (
    id TEXT PRIMARY KEY,
    booking_form_id TEXT NOT NULL,
    steps TEXT NOT NULL,               -- JSON {blocks, confirmation}
    published_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

ALTER TABLE appointments ADD COLUMN hold_expires_at BIGINT;
ALTER TABLE appointments ADD COLUMN intake_answers TEXT;
ALTER TABLE appointments ADD COLUMN invoice_id TEXT;
ALTER TABLE booking_requests ADD COLUMN intake_answers TEXT;

-- Money asked for with a booking. Stays on the server that asked, like payment_requests.
CREATE TABLE IF NOT EXISTS appointment_payments (
    appointment_id TEXT PRIMARY KEY,
    payment_request_id TEXT,
    conversation_id TEXT,              -- the WhatsApp chat it was booked in
    required BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    status TEXT NOT NULL,              -- waiting | paid | over
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS appointment_payments_request ON appointment_payments (payment_request_id);
CREATE INDEX IF NOT EXISTS appointment_payments_open ON appointment_payments (status);

-- A published version as a form at Meta, for each number.
CREATE TABLE IF NOT EXISTS whatsapp_flows (
    id TEXT PRIMARY KEY,
    whatsapp_phone_number_id TEXT NOT NULL,
    booking_form_version_id TEXT NOT NULL,
    meta_flow_id TEXT,
    status TEXT NOT NULL,              -- pending | published | failed | old
    last_error TEXT,
    created_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS whatsapp_flows_once ON whatsapp_flows (whatsapp_phone_number_id, booking_form_version_id);

-- A patient going through the steps on WhatsApp, in the form or in the chat.
CREATE TABLE IF NOT EXISTS booking_progress (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL,
    way TEXT NOT NULL,                 -- form | chat
    booking_form_version_id TEXT,      -- NULL: the built-in steps
    answers TEXT NOT NULL,
    status TEXT NOT NULL,              -- open | done | over
    appointment_id TEXT,
    told_at BIGINT,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS booking_progress_chat ON booking_progress (conversation_id, status);
