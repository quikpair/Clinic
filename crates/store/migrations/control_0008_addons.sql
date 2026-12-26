-- Plan add-ons: raise one limit, or turn one module on (mock-up tasks-kiosk-portal-operations.html).
CREATE TABLE IF NOT EXISTS addons (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    -- For a month, in paise.
    price BIGINT NOT NULL,
    -- A limit (clinics, doctors, staff, screens, whatsapp, patients, bookings), or module:<name>.
    gives TEXT NOT NULL,
    -- How much it adds to the limit; 1 for a module.
    amount BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
-- What a company agreed to: a copy, so changing an add-on never changes its companies.
CREATE TABLE IF NOT EXISTS company_addons (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    addon_id TEXT NOT NULL,
    name TEXT NOT NULL,
    price BIGINT NOT NULL,
    gives TEXT NOT NULL,
    amount BIGINT NOT NULL,
    quantity BIGINT NOT NULL,
    -- Set when it was removed: the day its paid month ends.
    ends_on TEXT,
    created_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS company_addons_one ON company_addons (tenant_id, addon_id);
-- The plan's own modules; tenants.modules also has those an add-on turned on. Empty: no add-on yet.
ALTER TABLE tenants ADD COLUMN plan_modules TEXT;
