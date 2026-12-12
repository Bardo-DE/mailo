SELECT op
FROM outbox
WHERE account = ? AND kind = 'folder'
ORDER BY id
