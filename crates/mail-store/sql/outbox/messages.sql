SELECT message
FROM outbox_message
WHERE outbox = ?
ORDER BY rowid
