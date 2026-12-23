-- Settings › Roles (admin setup, port step 1): the company's changes to a role's permissions. A permission with no
-- row here keeps the built-in default (clinicflow_domain::roles). Company admins always have everything.
CREATE TABLE IF NOT EXISTS role_permissions (
    id TEXT PRIMARY KEY,
    role_key TEXT NOT NULL,
    permission TEXT NOT NULL,
    allowed BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS role_permissions_key ON role_permissions (role_key, permission);
