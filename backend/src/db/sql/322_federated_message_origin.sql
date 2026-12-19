-- KT-2369: the contact a federated message arrived from (NULL: written on this
-- instance), so a peer revises only what it delivered; and the members a
-- message could not reach, so its author sees it was not delivered.
ALTER TABLE messages ADD COLUMN origin_contact_id TEXT;

-- A message of a shared discussion written before this column cannot be told
-- apart: a contact's or this side's. It is marked of unknown origin, so
-- neither this side nor a peer revises it.
UPDATE messages SET origin_contact_id = 'unknown-origin'
WHERE role = 'User'
  AND discussion_id IN (SELECT id FROM discussions WHERE shared_id IS NOT NULL);

CREATE TABLE IF NOT EXISTS message_undelivered (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    contact_id TEXT NOT NULL,
    pseudo TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (message_id, contact_id)
);
