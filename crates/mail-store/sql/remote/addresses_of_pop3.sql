SELECT r.message AS message, 'pop' AS protocol, 'INBOX' AS path, NULL AS uidvalidity, NULL AS uid, r.uidl AS token
FROM remote_pop3 r
WHERE r.message = ?
ORDER BY r.uidl
