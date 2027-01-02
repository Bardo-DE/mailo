SELECT m.message AS message, o.op AS op
FROM outbox o
JOIN outbox_message m ON m.outbox = o.id
WHERE o.account = ? AND o.kind = 'set_labels' AND o.superseded = 0
ORDER BY o.id
