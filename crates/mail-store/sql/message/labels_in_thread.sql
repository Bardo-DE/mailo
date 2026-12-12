SELECT l.message, l.label
FROM message m
JOIN message_label l ON l.message = m.id
WHERE m.thread = ?
ORDER BY l.message, l.label
