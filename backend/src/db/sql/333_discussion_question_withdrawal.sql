-- KT-2588, KT-2568 — an author takes back its own pending card, because the
-- decision was made elsewhere (`withdrawn`) or because a corrected card takes
-- its place (`replaced`). Neither is an answer: nobody decided anything on it.
--
-- `revision` grows when the owner reopens a withdrawn card, so a click sent
-- before the withdrawal no longer matches it. `history_json` keeps who took
-- the card back, why, and who reopened it.
--
-- SQLite cannot extend a CHECK constraint in place; rebuild the table
-- additively, retaining every row, column and index. No table references
-- discussion_questions, so the rebuild deletes nothing elsewhere.
CREATE TABLE discussion_questions_next (
    id TEXT PRIMARY KEY,
    discussion_id TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    source_message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    fence_index INTEGER NOT NULL,
    question_key TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK(state IN ('pending', 'answered', 'declined', 'cancelled',
                        'withdrawn', 'replaced')),
    answer_json TEXT,
    answer_idempotency_key TEXT,
    requester_connection_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    resume_state TEXT,
    resume_run_id TEXT,
    resume_error TEXT,
    cancelled_by TEXT,
    cancelled_at TEXT,
    revision INTEGER NOT NULL DEFAULT 1,
    history_json TEXT,
    UNIQUE(discussion_id, question_key),
    UNIQUE(source_message_id, fence_index)
);
INSERT INTO discussion_questions_next
    (id, discussion_id, source_message_id, fence_index, question_key,
     payload_json, state, answer_json, answer_idempotency_key,
     requester_connection_id, created_at, updated_at,
     resume_state, resume_run_id, resume_error, cancelled_by, cancelled_at)
SELECT id, discussion_id, source_message_id, fence_index, question_key,
       payload_json, state, answer_json, answer_idempotency_key,
       requester_connection_id, created_at, updated_at,
       resume_state, resume_run_id, resume_error, cancelled_by, cancelled_at
FROM discussion_questions;
DROP TABLE discussion_questions;
ALTER TABLE discussion_questions_next RENAME TO discussion_questions;
CREATE INDEX idx_discussion_questions_pending
    ON discussion_questions(discussion_id, state, created_at);
CREATE INDEX idx_discussion_questions_resume_run
    ON discussion_questions(resume_run_id) WHERE resume_run_id IS NOT NULL;
