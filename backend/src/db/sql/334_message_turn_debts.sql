-- A turn whose author expects no answer: delivered like any other, never
-- counted among the turns its addressee still owes.
CREATE TABLE message_no_reply (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
);

-- A turn its addressee settled without posting. One row per session: settling
-- it for one CLI leaves it open for the others.
CREATE TABLE message_turn_settlements (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    cli_session_id INTEGER NOT NULL
        REFERENCES discussion_sessions(id) ON DELETE CASCADE,
    settled_at TEXT NOT NULL,
    PRIMARY KEY (cli_session_id, message_id)
);

CREATE INDEX idx_message_turn_settlements_message
    ON message_turn_settlements(message_id);
