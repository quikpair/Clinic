-- Port step 8c: patient portal sign-ins (today's portal_sessions). Kept on the server the patient signed in to, like
-- public_booking_otps: not synced. The token itself is never stored, only its hash.
CREATE TABLE IF NOT EXISTS portal_sessions (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL,
    phone TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS portal_sessions_token ON portal_sessions (token_hash);
CREATE INDEX IF NOT EXISTS portal_sessions_phone ON portal_sessions (phone);
