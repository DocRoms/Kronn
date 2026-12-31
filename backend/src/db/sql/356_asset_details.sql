-- KT-2079: what a person says of a file, and who brought it in and when it was made.
ALTER TABLE assets ADD COLUMN description TEXT NOT NULL DEFAULT '';
-- The number of the command-line session, kept as is: the session may be deleted.
ALTER TABLE asset_sources ADD COLUMN cli_session INTEGER;
-- When the content was made; created_at is when it entered the library.
ALTER TABLE asset_sources ADD COLUMN made_at TEXT;
UPDATE asset_sources SET
    cli_session = (SELECT launch_cli_session_id FROM media_jobs WHERE id = source_id),
    made_at = (SELECT completed_at FROM media_jobs WHERE id = source_id)
WHERE kind = 'media_job';
-- Which file of the generation it is: one may make several. Told by its size for the
-- rows written before, when one file only has it; NULL otherwise, told later by content.
ALTER TABLE asset_sources ADD COLUMN file_id TEXT;
UPDATE asset_sources SET file_id = (
    SELECT CASE WHEN COUNT(*) = 1 THEN MIN(f.id) END FROM context_files f JOIN assets a ON a.id = asset_sources.asset_id
    WHERE f.original_size = a.size AND f.id IN (
        SELECT context_file_id FROM media_jobs WHERE id = source_id
        UNION SELECT context_file_id FROM media_job_outputs WHERE job_id = source_id))
WHERE kind = 'media_job';
-- A person removed it from the library: it is not offered again.
ALTER TABLE context_files ADD COLUMN library_removed INTEGER NOT NULL DEFAULT 0;
-- KT-2077: the content of an attachment, taken the first time a library file of the
-- same size is opened. NULL: not compared yet; '': read, and not what was announced.
ALTER TABLE context_files ADD COLUMN sha256 TEXT;
CREATE INDEX idx_context_files_size ON context_files(original_size);
-- What was written in a project, as told by who wrote it. A history: the file may have
-- moved since. The same place written again is the same line.
CREATE TABLE asset_exports (
    asset_id    TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    folder      TEXT NOT NULL,
    path        TEXT NOT NULL,
    media_type  TEXT NOT NULL,
    size_bytes  INTEGER NOT NULL,
    width       INTEGER,
    height      INTEGER,
    creator     TEXT NOT NULL,
    cli_session INTEGER,
    times       INTEGER NOT NULL DEFAULT 1,
    exported_at TEXT NOT NULL,
    PRIMARY KEY (asset_id, folder, path)
);
