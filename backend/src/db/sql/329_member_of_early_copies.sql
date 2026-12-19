-- A copy received before Kronn 0.14.3 lists no member. Migration 323 bound it
-- to its host and left it without one, so it read as withdrawn and could no
-- longer be written in, as Kronn 0.15.3 still allowed. Its host is its member
-- again: its messages reach the host, which refuses them if it has withdrawn
-- the discussion since. A host to re-pair (migration 297, from 0.15.3, set
-- every contact paired before it so) is still the copy's host: until it is
-- paired again, a message written in the copy shows as not delivered to it.
-- A copy whose host is unknown, no longer a contact, or a request or refused
-- contact bound by its pseudo alone, and a discussion hosted here, have no
-- host to list.
-- A copy its host withdrew under 0.15.4 stays withdrawn: only a withdrawal
-- empties a copy's members, and it dates the change (`updated_at`), always
-- after migration 323 ran. On an upgrade from 0.15.3 the two migrations run
-- together, before any withdrawal.
UPDATE discussions
SET shared_with_json = json_array(shared_host_contact_id)
WHERE shared_with_json = '[]'
  AND EXISTS (SELECT 1 FROM contacts c WHERE c.id = discussions.shared_host_contact_id
              AND c.status IN ('accepted', 'needs_repair'))
  AND julianday(updated_at) < (
      SELECT julianday(applied_at) FROM _migrations
      WHERE name = '323_shared_discussion_host');
