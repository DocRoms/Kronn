-- KT-2355: the launch of a plugin a human approved, as the keyed digest of
-- what it runs. A config stored before this has its launch approved as it
-- stands: startup seals the mark below into that launch's digest, and a launch
-- changed since no longer matches it.
ALTER TABLE mcp_configs ADD COLUMN launch_approval TEXT;
UPDATE mcp_configs SET launch_approval = 'grandfathered';
