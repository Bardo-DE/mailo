INSERT INTO outbox (account, kind, op, draft, raw, folder, forward_id, attempts, next_attempt, parked, created_at, undo)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
