-- Control plane: which tenants exist and where their databases are. Portable SQL (Postgres and SQLite).
CREATE TABLE IF NOT EXISTS tenants (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    -- Sealed (encrypted) database URL; never logged.
    database_url_sealed TEXT NOT NULL,
    modules TEXT NOT NULL,
    whatsapp_numbers_limit BIGINT NOT NULL,
    status TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS tenants_slug ON tenants (slug);

-- Webhooks arrive at one URL for every tenant; the receiving number says whose they are.
CREATE TABLE IF NOT EXISTS wa_directory (
    phone_number_id TEXT PRIMARY KEY,
    waba_id TEXT NOT NULL,
    tenant_id TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS wa_directory_waba ON wa_directory (waba_id);
