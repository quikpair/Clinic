-- Plans with limits, ClinicFlow's own bills and opening a company to help (today's docs/subscriptions.md).
CREATE TABLE IF NOT EXISTS plans (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    -- For a month, in paise.
    price BIGINT NOT NULL,
    modules TEXT NOT NULL,
    -- JSON; a missing limit means no limit.
    limits TEXT NOT NULL,
    trial_days BIGINT NOT NULL,
    -- Shown to companies in Settings › Plan.
    is_public BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    sort BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
-- What the company agreed to: a copy, so changing a plan never changes its companies.
ALTER TABLE tenants ADD COLUMN plan_id TEXT;
ALTER TABLE tenants ADD COLUMN plan_name TEXT;
ALTER TABLE tenants ADD COLUMN plan_price BIGINT;
ALTER TABLE tenants ADD COLUMN plan_limits TEXT;
ALTER TABLE tenants ADD COLUMN trial_until TEXT;
ALTER TABLE tenants ADD COLUMN period_start TEXT;
ALTER TABLE tenants ADD COLUMN period_end TEXT;
-- JSON of the plan that starts when this month ends.
ALTER TABLE tenants ADD COLUMN plan_next TEXT;

CREATE TABLE IF NOT EXISTS company_bills (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    number TEXT NOT NULL,
    plan_name TEXT NOT NULL,
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL,
    amount BIGINT NOT NULL,
    -- open | paid | cancelled
    status TEXT NOT NULL,
    due_on TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    paid_at BIGINT,
    reference TEXT,
    -- The payment link last made for it.
    link_id TEXT,
    link_url TEXT,
    link_until BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS company_bills_number ON company_bills (number);
CREATE UNIQUE INDEX IF NOT EXISTS company_bills_period ON company_bills (tenant_id, period_start);

-- One use, for a minute.
CREATE TABLE IF NOT EXISTS help_tickets (
    code_hash TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    admin_id TEXT NOT NULL,
    helper TEXT NOT NULL,
    read_only BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);
