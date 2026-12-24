-- AI assistants (port step 16). Like sessions, these stay on the server they were made on: only hashes are kept.
CREATE TABLE IF NOT EXISTS ai_codes (
    code_hash TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    client_name TEXT NOT NULL,
    user_id TEXT NOT NULL,
    redirect_uri TEXT NOT NULL,
    challenge TEXT NOT NULL,
    may_write BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    used_at BIGINT
);

CREATE TABLE IF NOT EXISTS ai_connections (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    -- None: a personal token.
    client_id TEXT,
    name TEXT NOT NULL,
    may_write BIGINT NOT NULL,
    access_hash TEXT NOT NULL,
    access_expires_at BIGINT NOT NULL,
    refresh_hash TEXT,
    refresh_expires_at BIGINT,
    previous_refresh_hash TEXT,
    refreshed_at BIGINT,
    created_at BIGINT NOT NULL,
    last_used_at BIGINT,
    calls BIGINT NOT NULL,
    ended_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS ai_connections_access ON ai_connections (access_hash);
CREATE INDEX IF NOT EXISTS ai_connections_refresh ON ai_connections (refresh_hash);
CREATE INDEX IF NOT EXISTS ai_connections_previous ON ai_connections (previous_refresh_hash);

-- What each assistant did. Never what it sent or read.
CREATE TABLE IF NOT EXISTS ai_calls (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    path TEXT,
    status BIGINT NOT NULL,
    error TEXT,
    -- SHA-256 of a change, to refuse the same one twice in a row.
    change_hash TEXT,
    took_ms BIGINT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS ai_calls_connection ON ai_calls (connection_id, created_at);
