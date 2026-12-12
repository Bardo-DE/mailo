SELECT r.message AS message, 'jmap' AS protocol, '*' AS path, NULL AS uidvalidity, NULL AS uid, r.email_id AS token
FROM remote_jmap r
WHERE r.message = ?
ORDER BY r.email_id
