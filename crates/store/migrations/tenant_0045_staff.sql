-- Staff module, steps 3 and 4 (doc 13): leave, holidays, roster, the staff record and salary.
CREATE TABLE IF NOT EXISTS leave_types (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    days_a_year BIGINT NOT NULL,       -- 0: no limit
    is_paid BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

CREATE TABLE IF NOT EXISTS leave_requests (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    type_id TEXT NOT NULL,
    from_day TEXT NOT NULL,
    to_day TEXT NOT NULL,
    is_half BIGINT NOT NULL,           -- half of one day
    is_paid BIGINT NOT NULL,           -- as the type was when asked
    reason TEXT,
    status TEXT NOT NULL,              -- open | approved | rejected | cancelled
    created_at BIGINT NOT NULL,
    decided_by TEXT,
    decided_at BIGINT,
    decision_note TEXT,
    schedule_exception_id TEXT,        -- a doctor's: booking stops
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS leave_requests_user ON leave_requests (user_id, from_day);
CREATE INDEX IF NOT EXISTS leave_requests_status ON leave_requests (status, from_day);

CREATE TABLE IF NOT EXISTS holidays (
    id TEXT PRIMARY KEY,
    clinic_id TEXT,                    -- none: every clinic
    day TEXT NOT NULL,
    name TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS holidays_day ON holidays (day);

-- One day that differs from the person's usual shift. The id is "user:day", so two devices write the same row.
CREATE TABLE IF NOT EXISTS roster_entries (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    day TEXT NOT NULL,
    shift_id TEXT,                     -- none: off
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS roster_entries_day ON roster_entries (day);

-- From here on: no synced_at, so these are never copied to clinic PCs (doc 13 section 7).
CREATE TABLE IF NOT EXISTS staff_profiles (
    id TEXT PRIMARY KEY,               -- the user
    designation TEXT,
    joined_on TEXT,
    left_on TEXT,
    address TEXT,
    emergency_contact TEXT,
    bank_sealed TEXT,
    bank_hint TEXT,                    -- "HDFC Bank, ending 4321"
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS staff_documents (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,                -- "Nursing council registration"
    number TEXT,
    expires_on TEXT,
    reminded_for TEXT,                 -- the expiry already reminded about
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS staff_documents_user ON staff_documents (user_id);

-- A person's pay from a month on; the newest that has begun counts, so a raise never changes an old month.
CREATE TABLE IF NOT EXISTS staff_pay (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    from_month TEXT NOT NULL,
    pay TEXT NOT NULL,                 -- JSON: clinicflow_domain::payroll::Pay
    created_by TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS staff_pay_user ON staff_pay (user_id, from_month);

CREATE TABLE IF NOT EXISTS staff_advances (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    amount BIGINT NOT NULL,
    monthly BIGINT NOT NULL,           -- taken back from each salary
    given_on TEXT NOT NULL,
    note TEXT,
    expense_id TEXT,                   -- the money, in expenses
    given_by TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS staff_advances_user ON staff_advances (user_id);

CREATE TABLE IF NOT EXISTS payroll_runs (
    id TEXT PRIMARY KEY,
    month TEXT NOT NULL,
    status TEXT NOT NULL,              -- draft | approved | paid | cancelled
    created_by TEXT NOT NULL,
    approved_by TEXT,
    approved_at BIGINT,
    paid_by TEXT,
    paid_at BIGINT,
    cancel_reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS payroll_runs_month ON payroll_runs (month) WHERE status <> 'cancelled';

CREATE TABLE IF NOT EXISTS payroll_lines (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    pay TEXT NOT NULL,                 -- JSON, as it was
    time TEXT NOT NULL,                -- JSON: clinicflow_domain::payroll::Time
    base BIGINT NOT NULL,
    overtime BIGINT NOT NULL,
    allowances BIGINT NOT NULL,
    deductions BIGINT NOT NULL,
    advance BIGINT NOT NULL,
    adjust BIGINT NOT NULL,
    adjust_note TEXT,
    net BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS payroll_lines_person ON payroll_lines (run_id, user_id);
