-- Bank and cash accounts (port step 14a).
-- The two built-in ones have the ids 'cash' and 'bank' on every server and need no row until someone changes them.
-- Money written down before an account was stamped on it counts as 'cash' when paid in cash, else as 'bank'.
CREATE TABLE IF NOT EXISTS payment_accounts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,                -- cash | bank | wallet
    opening_balance BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- Money moved between accounts, or in and out for a reason that is no bill (rent, owner's money).
CREATE TABLE IF NOT EXISTS account_moves (
    id TEXT PRIMARY KEY,
    from_account_id TEXT,
    to_account_id TEXT,
    amount BIGINT NOT NULL,
    note TEXT,
    reference TEXT,
    moved_by TEXT,
    moved_at BIGINT NOT NULL,
    cancelled_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

ALTER TABLE refunds ADD COLUMN payment_account_id TEXT;
ALTER TABLE expenses ADD COLUMN payment_account_id TEXT;
ALTER TABLE payouts ADD COLUMN payment_account_id TEXT;
ALTER TABLE supplier_ledger_entries ADD COLUMN payment_account_id TEXT;
