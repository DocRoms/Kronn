-- KT-2677: a review an agent asked for, kept so its result outlives the call.
-- `result_json` holds the answers; the columns are what other features read.
CREATE TABLE review_requests (
    id TEXT PRIMARY KEY,
    discussion_id TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL,
    head_sha TEXT NOT NULL,
    base_sha TEXT NOT NULL,
    tree_sha TEXT NOT NULL,
    angle TEXT NOT NULL,
    requested_by TEXT,
    status TEXT NOT NULL CHECK (status IN ('running', 'done')),
    result_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE INDEX idx_review_requests_discussion ON review_requests(discussion_id);
CREATE INDEX idx_review_requests_tree ON review_requests(project_id, tree_sha);

-- One row per reviewer once the review is done: the model that answered, or the
-- first one asked when none did. `independent` is 0 whenever it is not certain
-- that another model family than the requester's answered.
CREATE TABLE review_request_reviewers (
    review_id TEXT NOT NULL REFERENCES review_requests(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    target TEXT NOT NULL,
    model TEXT,
    status TEXT NOT NULL CHECK (status IN ('answered', 'unreadable', 'failed')),
    findings_count INTEGER NOT NULL DEFAULT 0,
    independent INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (review_id, position)
);
