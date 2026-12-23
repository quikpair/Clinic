-- Sync between clinic PCs and the cloud (doc 03, D-4, D-10). Rows are copied whole; the newer change wins (HLC).
-- `synced_at`: when this database received the row from elsewhere (its own HLC), so a row that arrives late with an
-- old `updated_at` is still passed on to the other PCs.
ALTER TABLE organization_settings ADD COLUMN synced_at BIGINT;
ALTER TABLE clinics ADD COLUMN synced_at BIGINT;
ALTER TABLE departments ADD COLUMN synced_at BIGINT;
ALTER TABLE rooms ADD COLUMN synced_at BIGINT;
ALTER TABLE users ADD COLUMN synced_at BIGINT;
ALTER TABLE user_clinics ADD COLUMN synced_at BIGINT;
ALTER TABLE roles ADD COLUMN synced_at BIGINT;
ALTER TABLE user_roles ADD COLUMN synced_at BIGINT;
ALTER TABLE practitioners ADD COLUMN synced_at BIGINT;
ALTER TABLE practitioner_clinics ADD COLUMN synced_at BIGINT;
ALTER TABLE app_notifications ADD COLUMN synced_at BIGINT;
ALTER TABLE patients ADD COLUMN synced_at BIGINT;
ALTER TABLE patient_identifiers ADD COLUMN synced_at BIGINT;
ALTER TABLE patient_clinics ADD COLUMN synced_at BIGINT;
ALTER TABLE encounters ADD COLUMN synced_at BIGINT;
ALTER TABLE encounter_status_history ADD COLUMN synced_at BIGINT;
ALTER TABLE queues ADD COLUMN synced_at BIGINT;
ALTER TABLE queue_tokens ADD COLUMN synced_at BIGINT;
ALTER TABLE prescriptions ADD COLUMN synced_at BIGINT;
ALTER TABLE prescription_items ADD COLUMN synced_at BIGINT;
ALTER TABLE services ADD COLUMN synced_at BIGINT;
ALTER TABLE service_prices ADD COLUMN synced_at BIGINT;
ALTER TABLE payment_policies ADD COLUMN synced_at BIGINT;
ALTER TABLE credit_accounts ADD COLUMN synced_at BIGINT;
ALTER TABLE invoices ADD COLUMN synced_at BIGINT;
ALTER TABLE invoice_items ADD COLUMN synced_at BIGINT;
ALTER TABLE payments ADD COLUMN synced_at BIGINT;
ALTER TABLE payment_allocations ADD COLUMN synced_at BIGINT;
ALTER TABLE medicines ADD COLUMN synced_at BIGINT;
ALTER TABLE warehouses ADD COLUMN synced_at BIGINT;
ALTER TABLE inventory_locations ADD COLUMN synced_at BIGINT;
ALTER TABLE stock_batches ADD COLUMN synced_at BIGINT;
ALTER TABLE stock ADD COLUMN synced_at BIGINT;
ALTER TABLE stock_movements ADD COLUMN synced_at BIGINT;
ALTER TABLE pharmacy_orders ADD COLUMN synced_at BIGINT;
ALTER TABLE pharmacy_order_items ADD COLUMN synced_at BIGINT;
ALTER TABLE medication_dispenses ADD COLUMN synced_at BIGINT;
ALTER TABLE sales ADD COLUMN synced_at BIGINT;
ALTER TABLE sale_items ADD COLUMN synced_at BIGINT;
ALTER TABLE whatsapp_business_accounts ADD COLUMN synced_at BIGINT;
ALTER TABLE whatsapp_phone_numbers ADD COLUMN synced_at BIGINT;
ALTER TABLE whatsapp_conversations ADD COLUMN synced_at BIGINT;
ALTER TABLE whatsapp_messages ADD COLUMN synced_at BIGINT;

-- Cloud side: the clinic PCs connected to this company. Tokens are stored only as a SHA-256 hash.
CREATE TABLE IF NOT EXISTS sync_nodes (
    id TEXT PRIMARY KEY,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    device_id TEXT NOT NULL,
    token_hash TEXT NOT NULL,
    status TEXT NOT NULL,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    last_seen_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS sync_nodes_code ON sync_nodes (code);
CREATE UNIQUE INDEX IF NOT EXISTS sync_nodes_token ON sync_nodes (token_hash);

-- Clinic PC side: where the cloud is, this PC's code, its sealed token, and how far push and pull have got.
CREATE TABLE IF NOT EXISTS sync_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Rows that could not be applied (for example the same queue made in two places). A person looks at them.
CREATE TABLE IF NOT EXISTS sync_issues (
    id TEXT PRIMARY KEY,
    table_name TEXT NOT NULL,
    row_key TEXT NOT NULL,
    problem TEXT NOT NULL,
    row_data TEXT NOT NULL,
    origin_device TEXT,
    at BIGINT NOT NULL,
    resolved_at BIGINT
);
