-- The exact session a message addressed is a trace, not a link: the message
-- outlives it when it sits in another discussion, and the constraint refused to
-- delete the session's room. Session ids are never reused (AUTOINCREMENT).
CREATE TABLE message_targets_rebuilt (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    target_kind TEXT NOT NULL
        CHECK (target_kind IN ('discussion_agent', 'agent', 'cli')),
    agent_type TEXT NOT NULL,
    cli_session_id INTEGER,
    position INTEGER NOT NULL CHECK (position >= 0),
    model_tier TEXT
        CHECK (model_tier IS NULL OR model_tier IN ('economy', 'default', 'reasoning')),
    connection_id TEXT REFERENCES external_api_connections(id),
    PRIMARY KEY (message_id, position)
);

INSERT INTO message_targets_rebuilt (
    message_id, target_kind, agent_type, cli_session_id, position, model_tier, connection_id
)
SELECT message_id, target_kind, agent_type, cli_session_id, position, model_tier, connection_id
FROM message_targets;

DROP TABLE message_targets;
ALTER TABLE message_targets_rebuilt RENAME TO message_targets;

CREATE UNIQUE INDEX idx_message_targets_identity
ON message_targets(
    message_id,
    target_kind,
    agent_type,
    COALESCE(connection_id, ''),
    COALESCE(cli_session_id, -1)
);

CREATE INDEX idx_message_targets_agent
ON message_targets(agent_type, target_kind, message_id);
