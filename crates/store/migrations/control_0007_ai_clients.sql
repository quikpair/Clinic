-- AI assistants (port step 16): the apps that registered to connect. Which company is only known when someone approves.
CREATE TABLE IF NOT EXISTS ai_clients (
    client_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    -- JSON list.
    redirect_uris TEXT NOT NULL,
    -- Only for apps that keep a secret.
    secret_hash TEXT,
    created_at BIGINT NOT NULL,
    last_used_at BIGINT
);
