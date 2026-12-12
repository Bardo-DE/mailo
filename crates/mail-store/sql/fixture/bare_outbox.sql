INSERT INTO outbox (account, kind, op, next_attempt, created_at, undo)
VALUES (?, 'destroy', '{}', 0, 0, '{}')
RETURNING id
