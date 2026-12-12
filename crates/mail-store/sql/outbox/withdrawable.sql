SELECT id
FROM outbox
WHERE forward_id = ? AND attempts = 0 AND superseded = 0
ORDER BY id
LIMIT 1
