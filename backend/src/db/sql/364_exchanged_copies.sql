-- KT-2202 — the last exchange of each Artifact or workflow with a file: an export that left, or an
-- import that arrived. `origin` is the path of a repository bundle, '' for a file. The hash of the
-- definition exchanged and what the copy was then tell which side changed since, for a zip as well.
CREATE TABLE IF NOT EXISTS exchanged_copies (
    kind               TEXT NOT NULL CHECK (kind IN ('artifact', 'workflow')),
    target_id          TEXT NOT NULL,
    origin             TEXT NOT NULL,
    content_sha256     TEXT NOT NULL,
    target_fingerprint TEXT NOT NULL,
    exchanged_at       TEXT NOT NULL,
    PRIMARY KEY (kind, target_id)
);

-- KT-2202 — a bundle published again where it sits: what the working copy then holds (the ids git
-- gives its files, and their paths), and what the copy was. Until it is committed, HEAD is behind.
ALTER TABLE repository_bundle_imports ADD COLUMN published_oid TEXT;
ALTER TABLE repository_bundle_imports ADD COLUMN published_fingerprint TEXT;
ALTER TABLE repository_bundle_imports ADD COLUMN published_paths TEXT;
