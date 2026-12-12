-- ?3 limit, ?4 the earliest date or NULL; one address per message.
SELECT a.protocol, a.path, a.uidvalidity, a.uid, a.token
FROM in_mailbox a JOIN message m ON m.id = a.message
WHERE m.raw IS NULL AND (?4 IS NULL OR m.date >= ?4)
GROUP BY m.id
ORDER BY m.date DESC, m.id DESC
LIMIT ?3
