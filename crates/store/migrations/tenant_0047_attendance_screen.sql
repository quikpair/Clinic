-- Attendance screen (doc 13, 1.3): staff who never sign in, and the PIN people type on a paired screen at the desk.
ALTER TABLE users ADD COLUMN can_sign_in BIGINT NOT NULL DEFAULT 1;

-- The id is the user. Copied to clinic PCs, so the screen works there when the internet is off.
CREATE TABLE IF NOT EXISTS staff_pins (
    id TEXT PRIMARY KEY,
    pin_hash TEXT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- Wrong PINs, on this server only.
CREATE TABLE IF NOT EXISTS pin_tries (
    id TEXT PRIMARY KEY,               -- the user
    fails BIGINT NOT NULL,
    locked_until BIGINT NOT NULL       -- 0: not locked
);
