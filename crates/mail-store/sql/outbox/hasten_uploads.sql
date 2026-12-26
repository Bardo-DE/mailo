-- Not one a server refused: that waits out its backoff.
UPDATE outbox SET next_attempt = ?2
WHERE account = ?1 AND kind = 'keep_draft' AND superseded = 0 AND attempts = 0 AND next_attempt > ?2
