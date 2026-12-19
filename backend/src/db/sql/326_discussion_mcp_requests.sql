-- Only Kronn can create an MCP request. A question fence alone confers no authority.
CREATE TABLE discussion_mcp_requests (
    discussion_id TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    question_key TEXT NOT NULL,
    source_message_id TEXT NOT NULL,
    server TEXT NOT NULL,
    tool TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    approved_by TEXT,
    approved_at TEXT,
    PRIMARY KEY (discussion_id, question_key)
);
