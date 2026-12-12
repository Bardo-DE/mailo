INSERT INTO outbox (account, kind, op, draft, raw, folder, forward_id, attempts, next_attempt, created_at, undo)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
