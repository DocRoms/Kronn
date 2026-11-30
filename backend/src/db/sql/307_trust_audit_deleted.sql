-- A deleted audit run an agent opened holds its validation room to
-- Standard instead of freeing it, as a deleted room or run does (306): the
-- room survives a project deleted without its rooms, while the run goes with
-- the project. A human's audit (no opener row) leaves its room as it is.
CREATE TRIGGER IF NOT EXISTS trust_lenders_audit_deleted
BEFORE DELETE ON audit_runs
BEGIN
    INSERT OR IGNORE INTO trust_lenders
        (opened_kind, opened_id, lender_kind, lender_id, recorded_at)
    SELECT 'room', OLD.validation_discussion_id, 'held', OLD.id,
           strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
     WHERE OLD.validation_discussion_id IS NOT NULL
       AND OLD.validation_discussion_id <> ''
       AND EXISTS (SELECT 1 FROM discussions WHERE id = OLD.validation_discussion_id)
       AND EXISTS (SELECT 1 FROM trust_lenders
                    WHERE opened_kind = 'audit' AND opened_id = OLD.id);
    DELETE FROM trust_lenders WHERE opened_kind = 'audit' AND opened_id = OLD.id;
END;
