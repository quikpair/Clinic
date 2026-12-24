-- Port step 8e: which messages the person with a phone number wants, chosen in the patient portal, and their quiet
-- hours. Kept on the server that sends the messages, like portal_sessions: not synced.
CREATE TABLE IF NOT EXISTS portal_preferences (
    phone TEXT PRIMARY KEY,
    off TEXT NOT NULL,                 -- JSON list of the kinds and ways switched off
    quiet_from TEXT,                   -- HH:MM, clinic time
    quiet_to TEXT,
    updated_at BIGINT NOT NULL
);
