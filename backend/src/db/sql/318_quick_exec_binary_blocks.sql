-- KT-2212 (owner decision, 5 December 2026) — a human's refusal of an agent's
-- Quick Exec line blocks its command binary in the line's project: the trust
-- level never approves an agent's line of that project running that binary
-- again, until a human lifts the block explicitly. One row per project and
-- binary; a later refusal of the same binary updates the line and the date
-- the panel shows. `binary` is the command trimmed, ASCII-lowercased, with a
-- trailing `.exe`, `.cmd`, `.bat` or `.com` removed (`db::quick_execs::binary_of`).
-- No foreign key: deleting the refused line keeps the block.
--
-- This replaces the unreleased `quick_exec_refused_runs` (the refused program
-- digests of the same ticket), dropped here.
DROP TABLE IF EXISTS quick_exec_refused_runs;
CREATE TABLE IF NOT EXISTS quick_exec_binary_blocks (
    project_id      TEXT NOT NULL,
    binary          TEXT NOT NULL,
    quick_exec_id   TEXT NOT NULL,
    quick_exec_name TEXT NOT NULL,
    refused_at      TEXT NOT NULL,
    PRIMARY KEY (project_id, binary)
);
