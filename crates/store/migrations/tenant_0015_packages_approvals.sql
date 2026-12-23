-- Port step 7d: health packages and refund approvals (mock-up packages-and-approvals.html).

CREATE TABLE IF NOT EXISTS health_packages (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    -- Before GST; shared across the services by list price when billed.
    price BIGINT NOT NULL,
    is_active BIGINT NOT NULL,
    created_by TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);

CREATE TABLE IF NOT EXISTS health_package_items (
    id TEXT PRIMARY KEY,
    package_id TEXT NOT NULL,
    service_id TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    sort BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS health_package_items_package ON health_package_items (package_id);

CREATE TABLE IF NOT EXISTS refund_approvals (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    invoice_id TEXT NOT NULL,
    amount BIGINT NOT NULL,
    method_code TEXT NOT NULL,
    reason TEXT NOT NULL,
    reference TEXT,
    status TEXT NOT NULL,              -- pending | approved | rejected | completed | cancelled
    requested_by TEXT NOT NULL,
    requested_at BIGINT NOT NULL,
    decided_by TEXT,
    decided_at BIGINT,
    decision_note TEXT,
    refund_id TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS refund_approvals_invoice ON refund_approvals (invoice_id);
CREATE INDEX IF NOT EXISTS refund_approvals_status ON refund_approvals (status);
