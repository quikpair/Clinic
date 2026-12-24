-- Port step 3b: days (or part of a day) a clinic is closed. Times are clinic time, YYYY-MM-DDTHH:MM.
CREATE TABLE IF NOT EXISTS clinic_closures (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,             -- 23:59 = to the end of the day
    reason TEXT NOT NULL,              -- patients see it
    cancelled_count BIGINT NOT NULL,   -- bookings cancelled with it
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS clinic_closures_when ON clinic_closures (clinic_id, starts_at, ends_at);
