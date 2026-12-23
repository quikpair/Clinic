-- Port step 7e: counter sale returns, purchase orders (mock-up pharmacy-returns-orders.html).

CREATE TABLE IF NOT EXISTS sale_returns (
    id TEXT PRIMARY KEY,
    return_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    sale_id TEXT NOT NULL,
    invoice_id TEXT,
    total BIGINT NOT NULL,
    -- Of the total: taken off what was still owed, and given back.
    off_due BIGINT NOT NULL,
    refunded BIGINT NOT NULL,
    refund_id TEXT,
    reason TEXT NOT NULL,
    returned_by TEXT NOT NULL,
    returned_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS sale_returns_no ON sale_returns (return_no);
CREATE INDEX IF NOT EXISTS sale_returns_sale ON sale_returns (sale_id);

CREATE TABLE IF NOT EXISTS sale_return_items (
    id TEXT PRIMARY KEY,
    return_id TEXT NOT NULL,
    sale_item_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    quantity BIGINT NOT NULL,
    -- 1 = back on the shelf, 0 = set aside as damaged.
    to_shelf BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS sale_return_items_return ON sale_return_items (return_id);

CREATE TABLE IF NOT EXISTS purchase_orders (
    id TEXT PRIMARY KEY,
    order_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    supplier_id TEXT NOT NULL,
    status TEXT NOT NULL,              -- draft | waiting | approved | partly_received | received | cancelled
    total BIGINT NOT NULL,
    notes TEXT,
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    approved_by TEXT,
    approved_at BIGINT,
    cancel_reason TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS purchase_orders_no ON purchase_orders (order_no);
CREATE INDEX IF NOT EXISTS purchase_orders_status ON purchase_orders (status);

CREATE TABLE IF NOT EXISTS purchase_order_items (
    id TEXT PRIMARY KEY,
    order_id TEXT NOT NULL,
    medicine_id TEXT NOT NULL,
    -- Packs ordered and received so far (free packs not counted).
    packs BIGINT NOT NULL,
    received_packs BIGINT NOT NULL,
    cost_per_pack BIGINT NOT NULL,
    tax_rate BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE INDEX IF NOT EXISTS purchase_order_items_order ON purchase_order_items (order_id);

ALTER TABLE goods_receipts ADD COLUMN purchase_order_id TEXT;
