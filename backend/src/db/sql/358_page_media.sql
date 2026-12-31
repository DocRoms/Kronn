-- KT-2062: a revision of an Artifact says whether it may play video and sound.
ALTER TABLE live_page_revisions ADD COLUMN media INTEGER NOT NULL DEFAULT 0;
