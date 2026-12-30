-- KT-2757: several generations asked in one call. The request is kept as it was
-- asked, apart from the source each job ends up on, so the same call sent again
-- finds its batch even after a job moved to a fallback.
CREATE TABLE IF NOT EXISTS media_batches (
    id TEXT PRIMARY KEY,
    discussion_id TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    modality TEXT NOT NULL CHECK (modality IN ('image','video')),
    request_json TEXT NOT NULL,
    request_root_id TEXT,
    total INTEGER NOT NULL,
    -- Raised by each resume, so each round gives one notice.
    round INTEGER NOT NULL DEFAULT 1,
    wake_agent_json TEXT,
    sheet_file_id TEXT,
    -- Set once every job settled, the contact sheet is made and the notice is
    -- scheduled. NULL after a restart in between: the worker closes it again.
    closed_at TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_media_batches_open ON media_batches(id) WHERE closed_at IS NULL;

ALTER TABLE media_jobs ADD COLUMN batch_id TEXT;
ALTER TABLE media_jobs ADD COLUMN batch_index INTEGER;
CREATE INDEX IF NOT EXISTS idx_media_jobs_batch ON media_jobs(batch_id, batch_index)
    WHERE batch_id IS NOT NULL;
-- The source itself said this generation failed. Without it, one it accepted may still
-- be billed: it is followed again, never sent again.
ALTER TABLE media_jobs ADD COLUMN source_failed INTEGER NOT NULL DEFAULT 0;
