-- Signing in safely (today's MFA, password reset and device list, port step 1b). All of it stays on the server where the
-- person signs in; nothing here is synced.
ALTER TABLE sessions ADD COLUMN device_name TEXT;
ALTER TABLE sessions ADD COLUMN last_seen_at BIGINT;
CREATE TABLE IF NOT EXISTS two_step (
    user_id TEXT PRIMARY KEY,
    secret_sealed TEXT NOT NULL,
    confirmed_at BIGINT,               -- NULL: started, first code not entered yet
    last_step BIGINT NOT NULL,         -- a code works once
    recovery TEXT NOT NULL             -- JSON list of hashes, each used once
);
CREATE TABLE IF NOT EXISTS sign_in_tickets (
    token_hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL,                -- two_step | reset
    user_id TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    tries BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS sign_in_failures (
    id TEXT PRIMARY KEY,
    who TEXT NOT NULL,                 -- hash of the email and the address it came from
    at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS sign_in_failures_who ON sign_in_failures (who, at);
