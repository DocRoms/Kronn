-- KT-2074: the files of the library. One row per space (a project, or General when
-- project_id is NULL) and content; the bytes are on disk once, named by their hash.
CREATE TABLE IF NOT EXISTS assets (
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id),
    sha256 TEXT NOT NULL,
    media_type TEXT NOT NULL,
    size INTEGER NOT NULL,
    name TEXT NOT NULL,
    creator TEXT NOT NULL DEFAULT '',
    -- Made to tile. Kept apart from the recipe, which a copy does not carry.
    seamless INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
-- Two indexes, because NULL is never equal to NULL in a unique one.
CREATE UNIQUE INDEX IF NOT EXISTS idx_assets_project_content
    ON assets(project_id, sha256) WHERE project_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_assets_general_content
    ON assets(sha256) WHERE project_id IS NULL;
CREATE INDEX IF NOT EXISTS idx_assets_sha ON assets(sha256);
CREATE INDEX IF NOT EXISTS idx_assets_recent ON assets(created_at DESC, id);

-- Every way the content came in: the same picture can be generated, then uploaded.
CREATE TABLE IF NOT EXISTS asset_sources (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN
        ('upload','media_job','discussion_file','extraction','workflow_step','agent','copy')),
    source_id TEXT NOT NULL DEFAULT '',
    -- Kept as text: the discussion may be deleted, its files stay in the library.
    discussion_id TEXT,
    prompt TEXT,
    recipe_json TEXT,
    creator TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_asset_sources_asset ON asset_sources(asset_id);
CREATE INDEX IF NOT EXISTS idx_asset_sources_source ON asset_sources(kind, source_id);

CREATE TABLE IF NOT EXISTS asset_tags (
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    PRIMARY KEY (asset_id, tag)
);
CREATE INDEX IF NOT EXISTS idx_asset_tags_tag ON asset_tags(tag);

-- A deleted project's files go to General, like its pages. One that General already
-- holds gives it its origins and its tags.
CREATE TRIGGER IF NOT EXISTS assets_follow_deleted_project BEFORE DELETE ON projects
BEGIN
    UPDATE asset_sources SET asset_id = (
        SELECT g.id FROM assets p JOIN assets g ON g.sha256 = p.sha256 AND g.project_id IS NULL
        WHERE p.id = asset_sources.asset_id)
    WHERE asset_id IN (
        SELECT p.id FROM assets p JOIN assets g ON g.sha256 = p.sha256 AND g.project_id IS NULL
        WHERE p.project_id = OLD.id);
    INSERT OR IGNORE INTO asset_tags (asset_id, tag)
        SELECT g.id, t.tag FROM asset_tags t JOIN assets p ON p.id = t.asset_id
        JOIN assets g ON g.sha256 = p.sha256 AND g.project_id IS NULL
        WHERE p.project_id = OLD.id;
    UPDATE assets SET seamless = 1 WHERE project_id IS NULL AND sha256 IN
        (SELECT sha256 FROM assets WHERE project_id = OLD.id AND seamless = 1);
    DELETE FROM assets WHERE project_id = OLD.id
        AND sha256 IN (SELECT sha256 FROM assets WHERE project_id IS NULL);
    UPDATE assets SET project_id = NULL WHERE project_id = OLD.id;
END;

-- Why a finished generation is not in the library (a full space, a full disk). Its file
-- stays in the discussion, and can be added again without generating it again.
ALTER TABLE media_jobs ADD COLUMN library_error TEXT;
