SELECT id, attempts, next_attempt, parked
FROM outbox
WHERE account = ? AND kind = 'keep_draft' AND draft = ? AND superseded = 0
ORDER BY id
