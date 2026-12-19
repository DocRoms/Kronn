-- KT-2355: the catalogue entry a sync last recorded for a server row, as the
-- binary shipped it. A release then judges a launch « under the old row »
-- against what Kronn shipped before, never against its own catalogue.
ALTER TABLE mcp_servers ADD COLUMN shipped_json TEXT;
