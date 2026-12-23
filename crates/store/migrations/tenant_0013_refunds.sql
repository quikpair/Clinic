-- Port step 7b: money given back on a paid bill (mock-up docs/mockups/billing-desk.html). Paise.
CREATE TABLE IF NOT EXISTS refunds (
    id TEXT PRIMARY KEY,
    refund_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    invoice_id TEXT NOT NULL,
    payment_id TEXT NOT NULL,
    patient_id TEXT,
    method_code TEXT NOT NULL,
    amount BIGINT NOT NULL,
    reason TEXT NOT NULL,
    reference TEXT,
    refunded_by TEXT,
    refunded_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS refunds_invoice ON refunds (invoice_id);
CREATE INDEX IF NOT EXISTS refunds_day ON refunds (refunded_at);
