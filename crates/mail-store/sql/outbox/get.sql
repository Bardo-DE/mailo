SELECT id, account, op, forward_id, attempts, next_attempt, last_error, created_at, superseded, begun
FROM outbox
WHERE id = ?
