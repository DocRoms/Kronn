-- A cancellation and a failed test both block the PR. Remember which the
-- room knows so the first real failure on the same head is still news.
ALTER TABLE pull_request_ci
    ADD COLUMN cancelled INTEGER NOT NULL DEFAULT 0 CHECK (cancelled IN (0, 1));
