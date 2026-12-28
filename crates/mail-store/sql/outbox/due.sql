SELECT id, account, op, forward_id, attempts, next_attempt, last_error, created_at, superseded, begun
FROM outbox
WHERE account = ? AND next_attempt <= ? AND superseded = 0
ORDER BY id
