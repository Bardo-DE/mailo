SELECT 'pop' AS protocol, 'INBOX' AS path, NULL AS uidvalidity, NULL AS uid, r.uidl AS token
FROM remote_pop3 r
WHERE r.deleting = ? AND r.gone = 1
ORDER BY r.uidl
