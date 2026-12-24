-- Tables sync (doc 03) only with a synced_at column. These were made without one, so a clinic PC and ClinicFlow online
-- never exchanged them.
ALTER TABLE cash_shifts ADD COLUMN synced_at BIGINT;
ALTER TABLE expenses ADD COLUMN synced_at BIGINT;
ALTER TABLE practitioner_fee_rules ADD COLUMN synced_at BIGINT;
ALTER TABLE practitioner_earnings ADD COLUMN synced_at BIGINT;
ALTER TABLE payouts ADD COLUMN synced_at BIGINT;
ALTER TABLE health_packages ADD COLUMN synced_at BIGINT;
ALTER TABLE health_package_items ADD COLUMN synced_at BIGINT;
ALTER TABLE refund_approvals ADD COLUMN synced_at BIGINT;
ALTER TABLE sale_returns ADD COLUMN synced_at BIGINT;
ALTER TABLE sale_return_items ADD COLUMN synced_at BIGINT;
ALTER TABLE purchase_orders ADD COLUMN synced_at BIGINT;
ALTER TABLE purchase_order_items ADD COLUMN synced_at BIGINT;
ALTER TABLE patient_messages ADD COLUMN synced_at BIGINT;
ALTER TABLE visit_feedback ADD COLUMN synced_at BIGINT;
