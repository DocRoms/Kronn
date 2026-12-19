-- KT-2410: the contact button of Kronn 0.15.3 and older made a chat as a
-- discussion with no agent, shared with that one contact under an ordinary
-- shared id and titled "Chat — <contact>". Each such chat present at the
-- upgrade stays the one that contact's row opens. It is listed once, here: a
-- discussion made later is a chat by its `chat-` shared id alone.
CREATE TABLE IF NOT EXISTS legacy_contact_chats (
    discussion_id TEXT PRIMARY KEY REFERENCES discussions(id) ON DELETE CASCADE
);

-- Hosted here: no agent and one contact as its only member, whatever its
-- title (it may have been renamed).
INSERT OR IGNORE INTO legacy_contact_chats (discussion_id)
SELECT id FROM discussions
WHERE shared_id IS NOT NULL
  AND shared_host_contact_id IS NULL
  AND no_agent = 1
  AND json_valid(shared_with_json)
  AND json_array_length(shared_with_json) = 1;

-- Received: the copy of such a chat, bound by migration 323 to its host, its
-- only member, and titled "Chat — <this side> (shared by <host>)" here.
INSERT OR IGNORE INTO legacy_contact_chats (discussion_id)
SELECT d.id FROM discussions d
JOIN contacts c ON c.id = d.shared_host_contact_id
WHERE d.shared_id IS NOT NULL
  AND d.title GLOB 'Chat — *'
  AND json_valid(d.shared_with_json)
  AND d.shared_with_json = json_array(c.id);
