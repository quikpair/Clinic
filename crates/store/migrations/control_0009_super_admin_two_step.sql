-- Two-step sign-in for super admins. The same tables a company has (tenant_0030_sign_in), here user_id is the super
-- admin's id, so both use one piece of code (repo/sign_in.rs).
CREATE TABLE IF NOT EXISTS two_step (
    user_id TEXT PRIMARY KEY,
    secret_sealed TEXT NOT NULL,
    confirmed_at BIGINT,               -- NULL: started, first code not entered yet
    last_step BIGINT NOT NULL,         -- a code works once
    recovery TEXT NOT NULL             -- JSON list of hashes, each used once
);
CREATE TABLE IF NOT EXISTS sign_in_tickets (
    token_hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL,                -- super_admin
    user_id TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    tries BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS sign_in_failures (
    id TEXT PRIMARY KEY,
    who TEXT NOT NULL,
    at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS sign_in_failures_who ON sign_in_failures (who, at);
