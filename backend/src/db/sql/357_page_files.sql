-- KT-2521: a revision of an Artifact may hold files beside its index.html, which stays in
-- live_page_revisions.html. The bytes are in the store of the library, once per content.
CREATE TABLE IF NOT EXISTS live_page_revision_files (
    revision_id TEXT NOT NULL REFERENCES live_page_revisions(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    media_type TEXT NOT NULL,
    PRIMARY KEY (revision_id, path)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_live_page_revision_files_sha256
    ON live_page_revision_files(sha256);
