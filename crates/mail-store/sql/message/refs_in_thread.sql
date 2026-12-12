SELECT r.message, r.rfc_id
FROM message m
JOIN message_ref r ON r.message = m.id
WHERE m.thread = ?
ORDER BY r.message, r.position
