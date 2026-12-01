-- KT-2103: the journal keeps what a line says as data (who set a level, the
-- level before, a proof's kind, channel, route and object), as JSON, so the
-- screen can say it in the reader's language. NULL on older lines: they keep
-- their English subject and detail only.
ALTER TABLE trust_audit_log ADD COLUMN facts TEXT;
