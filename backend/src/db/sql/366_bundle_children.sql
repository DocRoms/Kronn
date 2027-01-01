-- KT-2313 (#953). What the import of an Artifact or a workflow made beside it: an update from
-- the same export replaces these copies. A resource it only reused has no row.
CREATE TABLE IF NOT EXISTS bundle_children (
    root_id     TEXT NOT NULL,
    kind        TEXT NOT NULL,
    source_id   TEXT NOT NULL,
    target_id   TEXT NOT NULL,
    -- 1: an import made it. 2: it did, and the export no longer holds it. 0: it was here
    -- before, and is never disabled when the export drops it.
    created     INTEGER NOT NULL,
    fingerprint TEXT NOT NULL,
    PRIMARY KEY (root_id, kind, source_id)
);
