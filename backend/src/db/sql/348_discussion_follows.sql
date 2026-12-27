-- Explicit room follows. A restarted backend resumes from the last delivered
-- observation. The session foreign key survives credential rotation.
CREATE TABLE discussion_follows (
    id TEXT PRIMARY KEY NOT NULL,
    discussion_id TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    cli_session_id INTEGER NOT NULL REFERENCES discussion_sessions(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    forge TEXT NOT NULL,
    repository TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('pr','run')),
    number INTEGER NOT NULL CHECK(number > 0),
    checked_at TEXT,
    unavailable INTEGER NOT NULL DEFAULT 0,
    head TEXT,
    verdict TEXT,
    review TEXT,
    UNIQUE (discussion_id, cli_session_id, project_id, forge, repository, kind, number)
);
CREATE INDEX discussion_follows_target ON discussion_follows(project_id, forge, repository, kind, number, checked_at);
