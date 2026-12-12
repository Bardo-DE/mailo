SELECT p.message AS message, p.outbox AS outbox, p.changes AS changes
FROM pending_change p
JOIN message m ON m.id = p.message
WHERE m.thread = ?
ORDER BY p.outbox, p.message
