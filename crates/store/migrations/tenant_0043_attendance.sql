-- Attendance (doc 13): each clinic's place, shifts, and who came when.
ALTER TABLE clinics ADD COLUMN geo_lat_e7 BIGINT;          -- degrees x 10^7
ALTER TABLE clinics ADD COLUMN geo_lng_e7 BIGINT;
ALTER TABLE clinics ADD COLUMN geo_radius_m BIGINT;
ALTER TABLE clinics ADD COLUMN attendance_on BIGINT NOT NULL DEFAULT 0;
ALTER TABLE clinics ADD COLUMN attendance_since TEXT;      -- the first day it was on: nobody is absent before it

CREATE TABLE IF NOT EXISTS shifts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    parts TEXT NOT NULL,               -- JSON: [{"start": minutes, "end": minutes}]
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- A person's shift from a day on. The newest that has begun counts, so a change never rewrites old days.
CREATE TABLE IF NOT EXISTS staff_shifts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    from_day TEXT NOT NULL,
    shift_id TEXT,                     -- none: hours are counted, never late
    off_days TEXT NOT NULL,            -- weekly off: 7 = Sunday; "6,7"
    checks_in BIGINT,                  -- 1 yes, 0 no; none: as the company's rule for their role
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS staff_shifts_user ON staff_shifts (user_id, from_day);

-- Lines are only added; what a day is comes from them. One exception: the exact point is blanked after 90 days.
CREATE TABLE IF NOT EXISTS attendance_punches (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    day TEXT NOT NULL,                 -- the shift's day: a night belongs to the day it began
    kind TEXT NOT NULL,                -- in | out | stay | ask
    at BIGINT,                         -- the time that counts; stay: the new limit; none: a manager fills it in
    made_at BIGINT NOT NULL,
    source TEXT NOT NULL,              -- phone | system | manager
    pairs_with TEXT,                   -- the check-in it belongs to
    shift TEXT,                        -- check-in: the shift as it was then (JSON)
    overtime_min BIGINT NOT NULL,
    distance_m BIGINT,
    accuracy_m BIGINT,
    lat_e7 BIGINT,
    lng_e7 BIGINT,
    device TEXT,
    reason TEXT,
    by_user TEXT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS attendance_punches_day ON attendance_punches (day, user_id);
CREATE INDEX IF NOT EXISTS attendance_punches_pair ON attendance_punches (pairs_with, kind);
CREATE INDEX IF NOT EXISTS attendance_punches_user ON attendance_punches (user_id, kind, made_at);

-- Tries that were refused, so a manager can settle a dispute.
CREATE TABLE IF NOT EXISTS attendance_refusals (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    day TEXT NOT NULL,
    kind TEXT NOT NULL,                -- in | out | stay
    at BIGINT NOT NULL,
    distance_m BIGINT NOT NULL,
    accuracy_m BIGINT NOT NULL,
    why TEXT NOT NULL,                 -- outside | weak
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS attendance_refusals_day ON attendance_refusals (user_id, day);

-- "I left at 18:20": a person asks, a manager decides.
CREATE TABLE IF NOT EXISTS attendance_requests (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    punch_id TEXT NOT NULL,            -- the check-in
    left_at BIGINT NOT NULL,
    reason TEXT NOT NULL,
    status TEXT NOT NULL,              -- open | done
    created_at BIGINT NOT NULL,
    decided_by TEXT,
    decided_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS attendance_requests_punch ON attendance_requests (punch_id, status);
CREATE INDEX IF NOT EXISTS attendance_requests_open ON attendance_requests (status, created_at);
