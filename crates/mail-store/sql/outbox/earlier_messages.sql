SELECT om.outbox AS outbox, om.message AS message
FROM outbox_message om
JOIN outbox o ON o.id = om.outbox
WHERE o.account = ? AND o.id < ? AND o.superseded = 0
ORDER BY o.id, om.rowid
