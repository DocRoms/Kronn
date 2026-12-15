-- KT-2371: the contact a received discussion came from (NULL: a discussion
-- hosted here), so this side never offers to take its host's access back and
-- words a refused message as the host's.
ALTER TABLE discussions ADD COLUMN shared_host_contact_id TEXT;

-- KT-2369: a copy made before this column. Kronn 0.15.3 and older titled a
-- copy "<title> (shared by <host pseudo>)" and listed its host as its only
-- member (or no member before 0.14.3): the copy is bound to the one contact
-- whose pseudo ends its title, when that contact is its only member or it has
-- none. A row hosted here has no such title.
UPDATE discussions
SET shared_host_contact_id = (
    SELECT c.id FROM contacts c
    WHERE length(discussions.title) > length(' (shared by ' || c.pseudo || ')')
      AND substr(discussions.title, -length(' (shared by ' || c.pseudo || ')'))
          = ' (shared by ' || c.pseudo || ')'
      AND discussions.shared_with_json IN ('[]', json_array(c.id))
)
WHERE shared_id IS NOT NULL
  AND shared_host_contact_id IS NULL
  AND (
    SELECT COUNT(*) FROM contacts c
    WHERE length(discussions.title) > length(' (shared by ' || c.pseudo || ')')
      AND substr(discussions.title, -length(' (shared by ' || c.pseudo || ')'))
          = ' (shared by ' || c.pseudo || ')'
      AND discussions.shared_with_json IN ('[]', json_array(c.id))
  ) = 1;

-- A copy whose title says it was shared but names no single such contact: its
-- host cannot be told. It is marked so (`db::discussions::HOST_UNKNOWN`),
-- never taken for a discussion hosted here.
UPDATE discussions
SET shared_host_contact_id = 'host-unknown'
WHERE shared_id IS NOT NULL
  AND shared_host_contact_id IS NULL
  AND instr(title, ' (shared by ') > 0
  AND substr(title, -1) = ')';
