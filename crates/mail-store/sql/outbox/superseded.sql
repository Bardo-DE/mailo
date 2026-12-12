SELECT id FROM outbox WHERE account = ? AND superseded = 1 ORDER BY id
