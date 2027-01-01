-- KT-2772. How many revisions this Artifact keeps: NULL follows the setting, 0 keeps them all.
ALTER TABLE live_pages ADD COLUMN revisions_kept INTEGER;
-- Removing a revision looks for what refers to it.
CREATE INDEX IF NOT EXISTS idx_live_page_actions_revision
    ON live_page_actions(live_page_revision_id);
CREATE INDEX IF NOT EXISTS idx_live_page_action_launches_revision
    ON live_page_action_launches(live_page_revision_id);
