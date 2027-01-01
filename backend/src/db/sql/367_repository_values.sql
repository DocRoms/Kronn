-- KT-1820 (#1068). Whether the files of a repository carry the values of a dataset. 0: what it
-- expects only. 1: its values, a person asked for them. 2: published with them before there was
-- a choice, which the next publication waits for.
ALTER TABLE live_page_datasets ADD COLUMN repository_values INTEGER NOT NULL DEFAULT 0;
UPDATE live_page_datasets SET repository_values = 2
 WHERE page_id IN (SELECT target_id FROM repository_resource_alignments WHERE kind = 'artifact');
