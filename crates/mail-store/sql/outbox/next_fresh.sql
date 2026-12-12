SELECT min(next_attempt)
FROM outbox
WHERE account = ? AND attempts = 0 AND next_attempt > ? AND superseded = 0
