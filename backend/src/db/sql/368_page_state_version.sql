-- KT-2523 (#1238). Names the save a page has, or that it has none: another one each time it is
-- written or cleared. NULL: not touched since this exists.
ALTER TABLE live_pages ADD COLUMN state_version TEXT;
