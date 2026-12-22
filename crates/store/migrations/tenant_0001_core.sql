-- Tenant database, core tables. Table and column names follow today's ClinicFlow (FHIR-aligned) schema, with the
-- four differences in D-8: one database per tenant (no organization_id), UUIDv7 TEXT ids, money in integer paise
-- (BIGINT), no triggers. Times are ms since epoch, or HLC in updated_at. Booleans are BIGINT 0/1.
-- Every synced table has version, updated_at (HLC), updated_by_device, deleted_at (doc 03).

-- ---------- sync plumbing (not synced themselves) ----------
CREATE TABLE IF NOT EXISTS change_log (
    id TEXT PRIMARY KEY,
    hlc BIGINT NOT NULL,
    device_id TEXT NOT NULL,
    table_name TEXT NOT NULL,
    row_id TEXT NOT NULL,
    op TEXT NOT NULL,
    data TEXT NOT NULL,
    pushed_at BIGINT
);
CREATE INDEX IF NOT EXISTS change_log_hlc ON change_log (hlc);

CREATE TABLE IF NOT EXISTS outbox (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    dedupe_key TEXT NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL,
    attempts BIGINT NOT NULL,
    run_at BIGINT NOT NULL,
    last_error TEXT,
    created_at BIGINT NOT NULL,
    done_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS outbox_key ON outbox (dedupe_key);
CREATE INDEX IF NOT EXISTS outbox_due ON outbox (status, run_at);

CREATE TABLE IF NOT EXISTS webhook_inbox (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    external_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL,
    attempts BIGINT NOT NULL,
    last_error TEXT,
    received_at BIGINT NOT NULL,
    processed_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS webhook_inbox_ext ON webhook_inbox (provider, external_id);
CREATE INDEX IF NOT EXISTS webhook_inbox_status ON webhook_inbox (status, received_at);

-- Today: number_sequences (organization_id, key, scope, period). scope = clinic id or '' (organization-wide),
-- period = '' | YYYY | YYYY-MM | YYYY-MM-DD. `last` bounds a device's reserved block (D-4).
CREATE TABLE IF NOT EXISTS number_sequences (
    key TEXT NOT NULL,
    scope TEXT NOT NULL,
    period TEXT NOT NULL,
    next_value BIGINT NOT NULL,
    last_value BIGINT NOT NULL,
    PRIMARY KEY (key, scope, period)
);

-- Today: organization_settings (key, value json). Holds the organization's code, name and numbering.* formats.
CREATE TABLE IF NOT EXISTS organization_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

-- ---------- organization, identity, access ----------
CREATE TABLE IF NOT EXISTS clinics (
    id TEXT PRIMARY KEY,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    address TEXT,
    map_url TEXT,
    phone TEXT,
    phone_e164 TEXT,
    email TEXT,
    timezone TEXT NOT NULL,
    working_hours TEXT,
    token_settings TEXT,
    booking_settings TEXT,
    pharmacy_settings TEXT,
    status TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS clinics_code ON clinics (code);

CREATE TABLE IF NOT EXISTS departments (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    status TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS departments_code ON departments (clinic_id, code);

CREATE TABLE IF NOT EXISTS rooms (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    department_id TEXT,
    name TEXT NOT NULL,
    floor TEXT,
    status TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    email TEXT NOT NULL,
    phone TEXT,
    phone_e164 TEXT,
    password_hash TEXT NOT NULL,
    status TEXT NOT NULL,
    locale TEXT,
    last_login_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS users_email ON users (email);

CREATE TABLE IF NOT EXISTS user_clinics (
    user_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    is_default BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    PRIMARY KEY (user_id, clinic_id)
);

CREATE TABLE IF NOT EXISTS roles (
    id TEXT PRIMARY KEY,
    key TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    is_system BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS roles_key ON roles (key);

-- clinic_id NULL = the whole organization. Today's generated clinic_key is written by the code ('' when NULL).
CREATE TABLE IF NOT EXISTS user_roles (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    role_id TEXT NOT NULL,
    clinic_id TEXT,
    clinic_key TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS user_roles_key ON user_roles (user_id, role_id, clinic_key);

-- Sign-in sessions on this node (not synced). Tokens are stored only as a SHA-256 hash.
CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);

-- ---------- practitioners (FHIR Practitioner / PractitionerRole) ----------
CREATE TABLE IF NOT EXISTS practitioners (
    id TEXT PRIMARY KEY,
    user_id TEXT,
    title TEXT,
    name TEXT NOT NULL,
    qualification TEXT,
    speciality TEXT,
    registration_no TEXT,
    registration_council TEXT,
    gender TEXT,
    phone TEXT,
    email TEXT,
    status TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS practitioners_user ON practitioners (user_id);

CREATE TABLE IF NOT EXISTS practitioner_clinics (
    id TEXT PRIMARY KEY,
    practitioner_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    department_id TEXT,
    room_id TEXT,
    token_prefix TEXT,
    consultation_fee BIGINT,
    follow_up_fee BIGINT,
    follow_up_days BIGINT,
    is_bookable_online BIGINT NOT NULL,
    booking_window_days BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS practitioner_clinics_key ON practitioner_clinics (practitioner_id, clinic_id);

-- ---------- notifications ----------
CREATE TABLE IF NOT EXISTS app_notifications (
    id TEXT PRIMARY KEY,
    clinic_id TEXT,
    user_id TEXT NOT NULL,
    type TEXT NOT NULL,
    priority TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT,
    action_url TEXT,
    data TEXT,
    read_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS app_notifications_user ON app_notifications (user_id, created_at);
