-- The submission of one draft, held for Undo: its draft is queued, so not one held for a later
-- time. Never tried, so not one waiting out a backoff.
UPDATE outbox SET next_attempt = ?2
WHERE draft = ?1 AND kind = 'submit' AND superseded = 0 AND attempts = 0 AND next_attempt > ?2
  AND EXISTS (SELECT 1 FROM draft WHERE draft.id = outbox.draft AND draft.state = 'queued')
