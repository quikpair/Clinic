-- Who did it, for Settings › Activity (port step 1c). The log stays on the server it was written on.
ALTER TABLE change_log ADD COLUMN user_id TEXT;
CREATE INDEX IF NOT EXISTS change_log_user ON change_log (user_id, hlc);
-- The part of an online request that is the fee the patient pays for paying online.
ALTER TABLE payment_requests ADD COLUMN fee BIGINT NOT NULL DEFAULT 0;
