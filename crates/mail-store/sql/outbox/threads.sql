SELECT DISTINCT thread
FROM message
WHERE id IN (SELECT message FROM outbox_message WHERE outbox = ?1
             UNION
             SELECT message FROM pending_change WHERE outbox = ?1)
