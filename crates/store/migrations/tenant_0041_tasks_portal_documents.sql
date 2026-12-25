-- Staff tasks (today's tasks): for one person, or for everyone with a role at the clinic; the first to press Done closes it.
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    clinic_id TEXT NOT NULL,
    title TEXT NOT NULL,
    patient_id TEXT,
    owner_user_id TEXT,
    owner_role TEXT,
    due_on TEXT,
    status TEXT NOT NULL,              -- requested | completed
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    completed_by TEXT,
    completed_at BIGINT,
    version BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    updated_by_device TEXT NOT NULL,
    deleted_at BIGINT,
    synced_at BIGINT
);
CREATE INDEX IF NOT EXISTS tasks_owner ON tasks (status, owner_user_id);
CREATE INDEX IF NOT EXISTS tasks_role ON tasks (status, clinic_id, owner_role);
CREATE INDEX IF NOT EXISTS tasks_creator ON tasks (created_by, status);
CREATE INDEX IF NOT EXISTS tasks_patient ON tasks (patient_id);

-- Staff choose which papers the patient sees on the portal: off until someone turns it on.
ALTER TABLE patient_documents ADD COLUMN show_in_portal BIGINT NOT NULL DEFAULT 0;
