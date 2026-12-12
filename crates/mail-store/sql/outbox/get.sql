SELECT id, account, op, forward_id, attempts, next_attempt, last_error, created_at, superseded
FROM outbox
WHERE id = ?
