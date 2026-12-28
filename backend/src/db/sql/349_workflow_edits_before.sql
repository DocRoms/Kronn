-- KT-2089: what a workflow, or a resource it uses, was before the first agent
-- edit since a human last enabled the workflow. One row per edited resource.
CREATE TABLE workflow_edits_before (
    workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    before_json TEXT NOT NULL,
    omitted_json TEXT NOT NULL,
    edited_by TEXT NOT NULL,
    edited_at TEXT NOT NULL,
    PRIMARY KEY (workflow_id, kind, target_id)
);
