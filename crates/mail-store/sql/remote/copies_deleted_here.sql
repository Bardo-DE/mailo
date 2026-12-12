-- ?3 limit, ?4 the Trash role: held in full in the Trash, or tombstones.
SELECT a.protocol, a.path, a.uidvalidity, a.uid, a.token
FROM in_mailbox a JOIN message m ON m.id = a.message
WHERE m.role = ?4 AND m.raw IS NOT NULL
UNION
SELECT protocol, path, uidvalidity, uid, token FROM in_mailbox WHERE gone = 1
LIMIT ?3
