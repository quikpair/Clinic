-- The clinics a health package is offered at, separated by commas; NULL: every clinic (as today).
ALTER TABLE health_packages ADD COLUMN clinic_ids TEXT;
