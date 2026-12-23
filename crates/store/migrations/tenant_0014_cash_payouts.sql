-- Port step 7c: cash drawers with petty cash, doctors' revenue share and payouts (mock-up cash-and-payouts.html).

CREATE TABLE IF NOT EXISTS cash_shifts (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    status TEXT NOT NULL,              -- open | closed
    opening_float BIGINT NOT NULL,
    opened_at BIGINT NOT NULL,
    closed_at BIGINT,
    expected BIGINT,
    counted BIGINT,
    difference BIGINT,
    close_reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS cash_shifts_one_open ON cash_shifts (user_id) WHERE status = 'open';
CREATE INDEX IF NOT EXISTS cash_shifts_opened ON cash_shifts (opened_at);

-- Petty cash paid out of a drawer.
CREATE TABLE IF NOT EXISTS expenses (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    cash_shift_id TEXT,
    category TEXT NOT NULL,
    amount BIGINT NOT NULL,
    note TEXT,
    spent_by TEXT NOT NULL,
    spent_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS expenses_shift ON expenses (cash_shift_id);

ALTER TABLE refunds ADD COLUMN cash_shift_id TEXT;

CREATE TABLE IF NOT EXISTS practitioner_fee_rules (
    id TEXT PRIMARY KEY,
    practitioner_id TEXT NOT NULL,
    service_id TEXT,
    clinic_id TEXT,
    kind TEXT NOT NULL,                -- percent (hundredths of a percent) | fixed (paise per unit)
    value BIGINT NOT NULL,
    effective_from TEXT NOT NULL,
    effective_to TEXT,
    created_by TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS practitioner_fee_rules_doctor ON practitioner_fee_rules (practitioner_id);

-- One row per bill line when its bill is fully paid (kind share), and one per refund that takes part back
-- (kind taken_back, negative). Payouts settle everything earned up to a day.
CREATE TABLE IF NOT EXISTS practitioner_earnings (
    id TEXT PRIMARY KEY,
    practitioner_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    invoice_id TEXT NOT NULL,
    invoice_item_id TEXT NOT NULL,
    refund_id TEXT,
    rule_id TEXT,
    kind TEXT NOT NULL,                -- share | taken_back
    base BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    status TEXT NOT NULL,              -- earned | paid_out
    payout_id TEXT,
    earned_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS practitioner_earnings_doctor ON practitioner_earnings (practitioner_id, status);
CREATE INDEX IF NOT EXISTS practitioner_earnings_invoice ON practitioner_earnings (invoice_id);

CREATE TABLE IF NOT EXISTS payouts (
    id TEXT PRIMARY KEY,
    payout_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    practitioner_id TEXT NOT NULL,
    upto TEXT NOT NULL,
    lines BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    method_code TEXT NOT NULL,
    reference TEXT,
    paid_by TEXT NOT NULL,
    paid_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS payouts_no ON payouts (payout_no);
