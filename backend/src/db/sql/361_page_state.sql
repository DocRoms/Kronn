-- KT-2177. One shared save follows the Artifact through new revisions.
CREATE TABLE IF NOT EXISTS live_page_state (
    page_id TEXT PRIMARY KEY REFERENCES live_pages(id) ON DELETE CASCADE,
    value_json TEXT NOT NULL,
    saved_at TEXT NOT NULL
);
