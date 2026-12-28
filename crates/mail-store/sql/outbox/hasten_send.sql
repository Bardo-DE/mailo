-- The submission of one draft, held for Undo. Never tried, so not one waiting out a backoff.
UPDATE outbox SET next_attempt = ?2
WHERE draft = ?1 AND kind = 'submit' AND superseded = 0 AND attempts = 0 AND next_attempt > ?2
