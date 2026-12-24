-- Notifications on a staff member's own phone or computer. Kept on this server only, like the sign-ins they belong to.
CREATE TABLE IF NOT EXISTS staff_push (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL,          -- the sign-in that turned them on; signing out ends them
    user_id TEXT NOT NULL,
    endpoint TEXT NOT NULL,
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS staff_push_endpoint ON staff_push (endpoint);
CREATE INDEX IF NOT EXISTS staff_push_user ON staff_push (user_id);

-- The kinds a person does not want on their devices. The bell always shows them all.
CREATE TABLE IF NOT EXISTS notification_choices (
    user_id TEXT PRIMARY KEY,
    kinds_off TEXT NOT NULL
);
