-- The CI state of a pull request linked to a room, as last seen there. `state`
-- is what the room knows: NULL while no verdict was reached since the link.
CREATE TABLE pull_request_ci (
    discussion_id TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    repository    TEXT NOT NULL,
    number        INTEGER NOT NULL,
    head_sha      TEXT NOT NULL,
    state         TEXT CHECK (state IN ('green', 'red', 'approval')),
    closed        INTEGER NOT NULL DEFAULT 0 CHECK (closed IN (0, 1)),
    changed_at    TEXT NOT NULL,
    checked_at    TEXT NOT NULL,
    PRIMARY KEY (discussion_id, repository, number)
);
