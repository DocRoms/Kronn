-- KT-2409: why a member did not receive a message. `not_member`: it refused a
-- sender that is not a member there, or it cannot be reached (deleted, or to
-- re-pair). `not_stored`: its Kronn could not save the message.
ALTER TABLE message_undelivered ADD COLUMN reason TEXT NOT NULL DEFAULT 'not_member';
