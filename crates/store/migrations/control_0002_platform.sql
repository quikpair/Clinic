-- Super admin (doc 18): where each company's data lives, super admin logins and their audit trail.
-- shared = a schema in the common database; own = its own database (ours, supplied, or a SQLite file on a hub).
ALTER TABLE tenants ADD COLUMN database_kind TEXT NOT NULL DEFAULT 'own';
-- shared: the company's schema in the common database (t_<slug>).
ALTER TABLE tenants ADD COLUMN schema_name TEXT;
-- Shown in super admin: host and database name, never the password.
ALTER TABLE tenants ADD COLUMN database_label TEXT;
-- After a move: the schema left in the common database until "Remove old copy".
ALTER TABLE tenants ADD COLUMN old_schema_name TEXT;
ALTER TABLE tenants ADD COLUMN last_error TEXT;
ALTER TABLE tenants ADD COLUMN moved_at BIGINT;

CREATE TABLE IF NOT EXISTS platform_admins (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    status TEXT NOT NULL,
    last_login_at BIGINT,
    created_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS platform_admins_email ON platform_admins (email);

CREATE TABLE IF NOT EXISTS platform_sessions (
    token_hash TEXT PRIMARY KEY,
    admin_id TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS platform_audit (
    id TEXT PRIMARY KEY,
    admin_id TEXT,
    action TEXT NOT NULL,
    tenant_id TEXT,
    detail TEXT,
    at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS platform_audit_at ON platform_audit (at);
