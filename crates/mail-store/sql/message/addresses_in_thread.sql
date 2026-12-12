SELECT a.message, a.kind, a.name, a.email
FROM message m
JOIN message_address a ON a.message = m.id
WHERE m.thread = ?
ORDER BY a.message, a.kind, a.position
