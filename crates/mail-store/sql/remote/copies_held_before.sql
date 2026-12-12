-- ?3 the instant, ?4 limit: held in full, and both dated and stored before it.
SELECT a.protocol, a.path, a.uidvalidity, a.uid, a.token
FROM in_mailbox a JOIN message m ON m.id = a.message
WHERE m.raw IS NOT NULL AND m.date < ?3 AND m.stored_at < ?3
ORDER BY m.date, m.id
LIMIT ?4
