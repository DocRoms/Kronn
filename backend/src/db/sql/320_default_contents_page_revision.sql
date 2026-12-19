-- KT-2344: the board revision Kronn last wrote. While the page's current
-- revision is still that one, nobody edited it: a newer shipped board then
-- replaces it as a new revision. NULL (an install before this): revision 1.
ALTER TABLE default_contents ADD COLUMN page_revision_id TEXT;
