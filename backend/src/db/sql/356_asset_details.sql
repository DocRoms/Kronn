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
