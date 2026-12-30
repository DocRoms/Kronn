-- KT-2753 — the exact model a person chose for an audit. NULL: the run used the
-- model of its tier. `model` keeps what the run's agent really served.
ALTER TABLE audit_runs ADD COLUMN requested_model TEXT;
