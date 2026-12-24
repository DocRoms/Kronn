-- KT-1328 — the pages an audit run read and the dependency watches it was handed,
-- as JSON, so the run that resumes it holds citations against them too. NULL on a
-- run made before this column: what it read is unknown.
ALTER TABLE audit_runs ADD COLUMN fetches TEXT;
