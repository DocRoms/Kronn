-- KT-2103: a level a human gave one agent in a scope, over the scope's own
-- level. `origin = 'migration'` marks a row written to keep an agent's
-- behaviour from the old per-agent switch: it decides confinement only.
CREATE TABLE IF NOT EXISTS trust_agent_levels (
    scope     TEXT NOT NULL CHECK (scope IN ('instance', 'workflow', 'room')),
    scope_id  TEXT NOT NULL DEFAULT '',
    agent     TEXT NOT NULL,
    level     TEXT NOT NULL CHECK (level IN ('standard', 'trusted', 'full')),
    origin    TEXT NOT NULL DEFAULT 'human' CHECK (origin IN ('human', 'migration')),
    set_by    TEXT NOT NULL,
    set_at    TEXT NOT NULL,
    PRIMARY KEY (scope, scope_id, agent)
);

-- The journal names the agent of an exception; the message records the access
-- the launch ran with (JSON).
ALTER TABLE trust_audit_log ADD COLUMN agent TEXT;
ALTER TABLE messages ADD COLUMN access TEXT;

-- 282's triggers, now also dropping the exceptions of the deleted scope.
DROP TRIGGER IF EXISTS trust_forget_room;
DROP TRIGGER IF EXISTS trust_forget_workflow;

CREATE TRIGGER trust_forget_room AFTER DELETE ON discussions
BEGIN
    DELETE FROM trust_settings WHERE scope = 'room' AND scope_id = OLD.id;
    DELETE FROM trust_agent_levels WHERE scope = 'room' AND scope_id = OLD.id;
END;

CREATE TRIGGER trust_forget_workflow AFTER DELETE ON workflows
BEGIN
    DELETE FROM trust_settings WHERE scope = 'workflow' AND scope_id = OLD.id;
    DELETE FROM trust_agent_levels WHERE scope = 'workflow' AND scope_id = OLD.id;
END;
