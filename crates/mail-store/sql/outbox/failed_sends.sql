-- The submissions that have failed and are still queued, newest first.
SELECT id, account, op, forward_id, attempts, next_attempt, last_error, created_at, superseded, begun, parked
FROM outbox
WHERE kind = 'submit' AND superseded = 0 AND last_error IS NOT NULL
ORDER BY id DESC
