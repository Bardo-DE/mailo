SELECT 'jmap' AS protocol, '*' AS path, NULL AS uidvalidity, NULL AS uid, r.email_id AS token
FROM remote_jmap r
WHERE r.deleting = ? AND r.gone = 1
ORDER BY r.email_id
