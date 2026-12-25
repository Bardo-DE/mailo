-- An address whose message has not been fetched is not held, whatever else is known of it.
SELECT protocol, path, uidvalidity, uid, token FROM in_mailbox
WHERE message IS NOT NULL OR gone = 1
ORDER BY path, uidvalidity, uid, token
