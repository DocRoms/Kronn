-- KT-2295: whether a trust level may open Docker to this project's integration
-- validations. Off by default: a container daemon runs outside the vault
-- sandbox and can mount Kronn's data directory. Only a human sets it.
ALTER TABLE projects ADD COLUMN validations_trust_docker INTEGER NOT NULL DEFAULT 0;
