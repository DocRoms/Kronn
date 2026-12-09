-- KT-2202 — which export bundle committed in a project's repository each
-- imported Artifact or workflow came from. The panel matches a bundle to the
-- copy its import made: `bundle_oid` is the git object id of the committed
-- bundle the import read, and
-- `target_fingerprint` the copy's definition right after the import, so each
-- side's later change is told apart. Local state, like the alignments.
CREATE TABLE IF NOT EXISTS repository_bundle_imports (
    project_id         TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    bundle_path        TEXT NOT NULL,
    kind               TEXT NOT NULL CHECK (kind IN ('artifact', 'workflow')),
    target_id          TEXT NOT NULL,
    bundle_oid         TEXT NOT NULL,
    target_fingerprint TEXT NOT NULL,
    imported_at        TEXT NOT NULL,
    PRIMARY KEY (project_id, bundle_path)
);
