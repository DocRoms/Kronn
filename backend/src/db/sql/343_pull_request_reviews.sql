-- KT-2595. The same public summary goes to the room and the local bell.
-- A known verdict without reviews must stay quiet across an upgrade.
ALTER TABLE pull_request_ci ADD COLUMN reviews TEXT NOT NULL DEFAULT '';
-- Last successful Git comparison. Task tags and findings are always read live.
ALTER TABLE pull_request_ci ADD COLUMN review_context TEXT;
