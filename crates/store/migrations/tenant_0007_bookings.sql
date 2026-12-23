-- Port step 3: bookings (mock-up docs/mockups/bookings.html). Today's appointments, appointment_status_history,
-- appointment_waitlist, booking_requests, appointment_cancellation_batches, public_booking_otps.
-- Times are clinic time 'YYYY-MM-DDTHH:MM' (today's app stores UTC; converted on import).

-- status: booked | confirmed | checked_in | completed | cancelled | no_show | rescheduled.
-- source: reception | public_web | whatsapp | patient_portal | api. visit_type: new | follow_up.
CREATE TABLE IF NOT EXISTS appointments (
    id TEXT PRIMARY KEY,
    appointment_no TEXT NOT NULL,
    clinic_id TEXT NOT NULL,
    department_id TEXT,
    practitioner_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    token_number BIGINT,
    token_marker TEXT,
    token_session_starts_at TEXT,
    token_session_ends_at TEXT,
    status TEXT NOT NULL,
    source TEXT NOT NULL,
    visit_type TEXT NOT NULL,
    booked_by_user_id TEXT,
    idempotency_key TEXT,
    notes TEXT,
    cancellation_reason TEXT,
    cancellation_batch_id TEXT,
    rescheduled_from_id TEXT,
    encounter_id TEXT,
    counted_in_usage_period TEXT,
    confirmed_at BIGINT,
    cancelled_at BIGINT,
    checked_in_at BIGINT,
    completed_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS appointments_day ON appointments (clinic_id, starts_at);
CREATE INDEX IF NOT EXISTS appointments_doctor ON appointments (practitioner_id, starts_at);
CREATE INDEX IF NOT EXISTS appointments_patient ON appointments (patient_id);

CREATE TABLE IF NOT EXISTS appointment_status_history (
    id TEXT PRIMARY KEY,
    appointment_id TEXT NOT NULL,
    from_status TEXT,
    to_status TEXT NOT NULL,
    actor_user_id TEXT,
    reason TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS appointment_status_history_of ON appointment_status_history (appointment_id);

-- status: waiting | offered | booked | cancelled | expired. preferred_time: any | morning | afternoon | evening.
CREATE TABLE IF NOT EXISTS appointment_waitlist (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    practitioner_id TEXT,
    patient_id TEXT NOT NULL,
    preferred_from TEXT NOT NULL,
    preferred_to TEXT NOT NULL,
    preferred_time TEXT NOT NULL,
    status TEXT NOT NULL,
    offered_starts_at TEXT,
    offered_at BIGINT,
    appointment_id TEXT,
    notes TEXT,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS appointment_waitlist_open ON appointment_waitlist (clinic_id, status);

-- Patients who asked for a day; staff give the time. status: requested | confirmed | declined. period: day parts.
CREATE TABLE IF NOT EXISTS booking_requests (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    practitioner_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    preferred_date TEXT NOT NULL,
    period TEXT NOT NULL,
    status TEXT NOT NULL,
    appointment_id TEXT,
    source TEXT NOT NULL,
    decline_reason TEXT,
    handled_by TEXT,
    handled_at BIGINT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS booking_requests_open ON booking_requests (clinic_id, status);

CREATE TABLE IF NOT EXISTS appointment_cancellation_batches (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    practitioner_id TEXT,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    part TEXT NOT NULL,
    reason TEXT NOT NULL,
    block_time BIGINT NOT NULL,
    schedule_exception_id TEXT,
    cancelled_count BIGINT NOT NULL,
    skipped_count BIGINT NOT NULL,
    created_by TEXT,
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);

-- Online booking phone codes. Not synced (no sync columns): codes live where they were sent.
CREATE TABLE IF NOT EXISTS public_booking_otps (
    id TEXT PRIMARY KEY,
    phone TEXT NOT NULL,
    code_hash TEXT NOT NULL,
    attempts BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    used_at BIGINT,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS public_booking_otps_phone ON public_booking_otps (phone, created_at);
