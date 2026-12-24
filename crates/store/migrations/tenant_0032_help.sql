-- A session opened by the ClinicFlow team to help: their name, and whether they may change things.
ALTER TABLE sessions ADD COLUMN helper TEXT;
ALTER TABLE sessions ADD COLUMN read_only BIGINT NOT NULL DEFAULT 0;
