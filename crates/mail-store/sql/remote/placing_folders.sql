-- The folders the moves and copies queued for a message are taking it to, in queue order.
SELECT o.kind AS kind, f.path AS path
FROM pending_change p
JOIN outbox o ON o.id = p.outbox
JOIN folder f ON f.id = o.folder
WHERE p.message = ? AND o.kind IN ('file', 'copy')
ORDER BY o.id
