-- Paying online (today's gateway_accounts and payment_gateway_transactions, port step 9h). Both stay on the server that
-- talks to the gateway. The money itself becomes an ordinary payment, which is synced like any other.
CREATE TABLE IF NOT EXISTS payment_gateway (
    id TEXT PRIMARY KEY,               -- 'razorpay'
    key_id TEXT NOT NULL,
    secret_sealed TEXT NOT NULL,
    webhook_sealed TEXT,
    changed_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS payment_requests (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,                -- link | upi_qr
    invoice_ids TEXT NOT NULL,         -- JSON list, oldest bill first
    first_invoice_id TEXT NOT NULL,
    amount BIGINT NOT NULL,
    status TEXT NOT NULL,              -- creating | created | paid | expired | cancelled | failed
    external_id TEXT,
    url TEXT,
    image_url TEXT,
    created_by_user_id TEXT,           -- NULL: the patient, in the portal
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    checked_at BIGINT,
    paid_at BIGINT,
    gateway_payment_id TEXT,
    receipt_no TEXT,
    excess BIGINT NOT NULL             -- paid, but its bills were already settled: to give back in Razorpay
);
CREATE UNIQUE INDEX IF NOT EXISTS payment_requests_external ON payment_requests (external_id);
CREATE INDEX IF NOT EXISTS payment_requests_open ON payment_requests (status, checked_at);
CREATE INDEX IF NOT EXISTS payment_requests_bill ON payment_requests (first_invoice_id, created_at);
