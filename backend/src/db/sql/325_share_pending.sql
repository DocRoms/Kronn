-- KT-2401: the members a discussion hosted here was shared with that have not
-- received it yet (a JSON array of contact ids). A member offline at the share
-- gets it as soon as its link comes up; the list empties once it is sent.
ALTER TABLE discussions ADD COLUMN share_pending_json TEXT NOT NULL DEFAULT '[]';
