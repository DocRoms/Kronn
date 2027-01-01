-- KT-2202. What the README of an export keeps with the object: its language, and the text
-- people wrote around the block Kronn generates.
CREATE TABLE IF NOT EXISTS export_readmes (
    kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    language TEXT NOT NULL,
    text_before TEXT NOT NULL DEFAULT '',
    text_after TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (kind, target_id)
);
CREATE TRIGGER IF NOT EXISTS export_readme_of_workflow AFTER DELETE ON workflows
BEGIN DELETE FROM export_readmes WHERE kind = 'workflow' AND target_id = OLD.id; END;
CREATE TRIGGER IF NOT EXISTS export_readme_of_artifact AFTER DELETE ON live_pages
BEGIN DELETE FROM export_readmes WHERE kind = 'artifact' AND target_id = OLD.id; END;
CREATE TRIGGER IF NOT EXISTS export_readme_of_quick_prompt AFTER DELETE ON quick_prompts
BEGIN DELETE FROM export_readmes WHERE kind = 'quick_prompt' AND target_id = OLD.id; END;
CREATE TRIGGER IF NOT EXISTS export_readme_of_quick_api AFTER DELETE ON quick_apis
BEGIN DELETE FROM export_readmes WHERE kind = 'quick_api' AND target_id = OLD.id; END;
CREATE TRIGGER IF NOT EXISTS export_readme_of_quick_exec AFTER DELETE ON quick_execs
BEGIN DELETE FROM export_readmes WHERE kind = 'quick_exec' AND target_id = OLD.id; END;
