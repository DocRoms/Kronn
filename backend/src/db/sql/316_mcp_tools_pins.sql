-- KT-2257 — the `tools/list` answer of each MCP connection, as Kronn read it.
-- The first complete answer is pinned (its hash and the tools it listed);
-- every later connection overwrites `last_*`. `drifted_at` is set by the
-- first answer whose hash differs from the pin and is never cleared here:
-- lot 1 only shows the change, accepting it is a later, human action.
-- `problem` is why the latest connection could not read the tools completely.
CREATE TABLE IF NOT EXISTS mcp_tools_pins (
    config_id         TEXT PRIMARY KEY REFERENCES mcp_configs(id) ON DELETE CASCADE,
    pinned_hash       TEXT,
    pinned_at         TEXT,
    pinned_tools_json TEXT,
    last_hash         TEXT,
    last_seen_at      TEXT,
    last_tools_json   TEXT,
    last_report_json  TEXT,
    drifted_at        TEXT,
    drift_json        TEXT,
    problem           TEXT,
    problem_at        TEXT
);
