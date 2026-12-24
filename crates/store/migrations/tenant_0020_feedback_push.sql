-- Port step 9e: how a patient rated a visit (today's visit_feedback, once per visit), and the phones that asked for
-- notifications (web push). A phone belongs to a portal sign-in and stays on the server it was made on: not synced.
CREATE TABLE IF NOT EXISTS visit_feedback (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    encounter_id TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    practitioner_id TEXT,
    rating BIGINT NOT NULL,            -- 1 to 5
    comment TEXT,
    channel TEXT NOT NULL,             -- portal | whatsapp
    created_at BIGINT NOT NULL,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT
);
CREATE UNIQUE INDEX IF NOT EXISTS visit_feedback_visit ON visit_feedback (encounter_id);
CREATE INDEX IF NOT EXISTS visit_feedback_created ON visit_feedback (created_at);
CREATE INDEX IF NOT EXISTS visit_feedback_patient ON visit_feedback (patient_id);
CREATE TABLE IF NOT EXISTS portal_push (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    endpoint TEXT NOT NULL,
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    link TEXT NOT NULL,                -- the page a tap opens
    created_at BIGINT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS portal_push_endpoint ON portal_push (endpoint);
CREATE INDEX IF NOT EXISTS portal_push_session ON portal_push (session_id);
