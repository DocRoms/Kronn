-- KT-2693: JSON names of tools this CLI needs to refresh. NULL when current.
ALTER TABLE discussion_sessions ADD COLUMN stale_tools TEXT;
