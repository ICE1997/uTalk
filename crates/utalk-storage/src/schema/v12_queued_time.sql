-- Version 12: when an outbox row was queued (milliseconds), so a 内网通
-- message delivered later carries its original time. Older rows stay NULL.
ALTER TABLE outbox ADD COLUMN queued_ms INTEGER;
