-- ABDM (port step 9f): one callback address serves every company. Which company a health facility id belongs to, and
-- which company made a request whose answer names no facility.
CREATE TABLE IF NOT EXISTS abdm_facilities (
    facility_id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    environment TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS abdm_requests (
    request_id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    environment TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
