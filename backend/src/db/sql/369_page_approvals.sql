-- KT-2774 (#1502): what a person let a page do again without its card. `fingerprint` covers
-- all of it, `shown` the same without the repository profiles, which the list cannot read.
CREATE TABLE live_page_approvals (
    id            TEXT PRIMARY KEY,
    page_id       TEXT NOT NULL REFERENCES live_pages(id) ON DELETE CASCADE,
    kind          TEXT NOT NULL CHECK(kind IN ('refresh','gate')),
    -- The dataset of a refresh, the step of a Gate.
    subject       TEXT NOT NULL,
    -- A Gate's answer; empty for a refresh.
    decision      TEXT NOT NULL DEFAULT '',
    -- The project of the run a Gate belongs to, empty for none: a page of no project
    -- decides in all, and one answer never covers another project.
    run_project   TEXT NOT NULL DEFAULT '',
    workflow_id   TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    fingerprint   TEXT NOT NULL,
    shown         TEXT NOT NULL,
    approved_at   TEXT NOT NULL,
    used_at       TEXT,
    UNIQUE (page_id, kind, subject, decision, workflow_id, run_project)
);

-- Data of the same name created later is not what was approved.
CREATE TRIGGER live_page_approvals_dataset_deleted AFTER DELETE ON live_page_datasets
BEGIN
    DELETE FROM live_page_approvals
    WHERE page_id = OLD.page_id AND kind = 'refresh' AND subject = OLD.name;
END;
