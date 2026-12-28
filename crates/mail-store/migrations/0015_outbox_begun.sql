-- Whether an attempt to send the message has begun whose end is not written down: one found so was
-- on its way when mailo stopped, and the server may have it.
ALTER TABLE outbox ADD COLUMN begun INTEGER NOT NULL DEFAULT 0 CHECK (begun IN (0, 1));
