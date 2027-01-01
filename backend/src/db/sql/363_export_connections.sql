-- KT-2202. An export names a connection by plugin and name, never by its id here. What each
-- object calls a connection, at each place it uses one, is kept, in the
-- order of its file, so an update finds it again and an export gives it back. An empty
-- connection_id is a name still to bind.
CREATE TABLE IF NOT EXISTS export_connections (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    place TEXT NOT NULL,
    reference TEXT NOT NULL,
    connection_id TEXT NOT NULL,
    UNIQUE (kind, target_id, place, reference)
);
CREATE TRIGGER IF NOT EXISTS export_connections_of_workflow AFTER DELETE ON workflows
BEGIN DELETE FROM export_connections WHERE kind = 'workflow' AND target_id = OLD.id; END;
CREATE TRIGGER IF NOT EXISTS export_connections_of_quick_prompt AFTER DELETE ON quick_prompts
BEGIN DELETE FROM export_connections WHERE kind = 'quick_prompt' AND target_id = OLD.id; END;
CREATE TRIGGER IF NOT EXISTS export_connections_of_quick_api AFTER DELETE ON quick_apis
BEGIN DELETE FROM export_connections WHERE kind = 'quick_api' AND target_id = OLD.id; END;
