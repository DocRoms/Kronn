-- KT-2729: ComfyUI workflows a person brings. An edit is a draft beside the version a
-- person approved, which keeps running until the draft is approved in its turn.
CREATE TABLE media_workflows (
    id TEXT PRIMARY KEY,
    -- Where a draft comes from, while nobody approved it: only that space sees it.
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    discussion_id TEXT REFERENCES discussions(id) ON DELETE SET NULL,
    creator TEXT NOT NULL,
    draft_json TEXT,
    draft_by TEXT,
    approved_json TEXT,
    -- Of the graph, its declarations and the address it was approved for.
    approved_digest TEXT,
    approved_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (draft_json IS NOT NULL OR approved_json IS NOT NULL),
    CHECK ((approved_json IS NULL) = (approved_digest IS NULL))
);

-- Every file a job made, in the declared order. The job itself names the first one.
CREATE TABLE media_job_outputs (
    job_id TEXT NOT NULL REFERENCES media_jobs(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('image','video','file')),
    context_file_id TEXT NOT NULL,
    PRIMARY KEY (job_id, position)
);
-- The third modality, `file`, is added by `widen_check` in migrations.rs: SQLite
-- cannot change a CHECK, and media_jobs has rows that point at it.
