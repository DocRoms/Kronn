-- KT-2522: every save of a workflow's definition is a revision, kept as the files of
-- core::workflow_folder. No foreign key to workflows: restoring an archive replaces the
-- rows of workflows, and must not take their history with them.
CREATE TABLE IF NOT EXISTS workflow_revisions (
    id            TEXT PRIMARY KEY,
    workflow_id   TEXT NOT NULL,
    revision      INTEGER NOT NULL,
    digest        TEXT NOT NULL,
    -- The project and the projects served when it was written: an agent reads no other.
    place         TEXT NOT NULL,
    author_kind   TEXT NOT NULL,
    author        TEXT,
    restored_from INTEGER,
    created_at    TEXT NOT NULL,
    UNIQUE (workflow_id, revision)
);
CREATE TABLE IF NOT EXISTS workflow_revision_blobs (
    sha256  TEXT PRIMARY KEY,
    content TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_revision_files (
    revision_id TEXT NOT NULL REFERENCES workflow_revisions(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    sha256      TEXT NOT NULL REFERENCES workflow_revision_blobs(sha256),
    PRIMARY KEY (revision_id, path)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_workflow_revision_files_sha256
    ON workflow_revision_files(sha256);
-- Pruning asks, for each old revision, whether a run froze it.
CREATE INDEX IF NOT EXISTS idx_workflow_run_pins_revision
    ON workflow_run_pins(content_json) WHERE kind = 'workflow_revision';
-- The revision a run executes. Kept after the run's pins are purged.
ALTER TABLE workflow_runs ADD COLUMN workflow_revision_id TEXT;
CREATE INDEX IF NOT EXISTS idx_workflow_runs_revision
    ON workflow_runs(workflow_revision_id) WHERE workflow_revision_id IS NOT NULL;
