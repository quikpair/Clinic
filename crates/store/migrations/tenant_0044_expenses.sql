-- Expenses (doc 14): petty cash rows stay as they are; the rest is money the clinic pays, now or later.
-- Every sum of money counts rows with status 'paid' only.
ALTER TABLE expenses ADD COLUMN status TEXT NOT NULL DEFAULT 'paid';   -- to_approve | to_pay | paid | cancelled
ALTER TABLE expenses ADD COLUMN source TEXT NOT NULL DEFAULT 'drawer'; -- drawer | manual | recurring | payroll | advance
ALTER TABLE expenses ADD COLUMN source_id TEXT;                        -- the monthly bill, or the salary run
ALTER TABLE expenses ADD COLUMN paid_to TEXT;
ALTER TABLE expenses ADD COLUMN bill_no TEXT;
ALTER TABLE expenses ADD COLUMN bill_day TEXT;
ALTER TABLE expenses ADD COLUMN due_day TEXT;
ALTER TABLE expenses ADD COLUMN gst_amount BIGINT;                     -- inside amount
ALTER TABLE expenses ADD COLUMN decided_by TEXT;
ALTER TABLE expenses ADD COLUMN cancel_reason TEXT;
ALTER TABLE expenses ADD COLUMN file_disk TEXT;
ALTER TABLE expenses ADD COLUMN file_node TEXT;
ALTER TABLE expenses ADD COLUMN file_path TEXT;
ALTER TABLE expenses ADD COLUMN file_mime TEXT;
ALTER TABLE expenses ADD COLUMN file_name TEXT;
CREATE INDEX IF NOT EXISTS expenses_status ON expenses (status, spent_at);

-- Rent, internet, AMC: made each month as "to pay".
CREATE TABLE IF NOT EXISTS recurring_expenses (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    category TEXT NOT NULL,
    paid_to TEXT,
    amount BIGINT NOT NULL,
    gst_amount BIGINT,
    note TEXT,
    due_date BIGINT NOT NULL,          -- day of the month, 1 to 28
    from_month TEXT NOT NULL,          -- YYYY-MM
    is_active BIGINT NOT NULL,
    created_by TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
