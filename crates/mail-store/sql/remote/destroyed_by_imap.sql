SELECT 'imap' AS protocol, f.path AS path, r.uidvalidity AS uidvalidity, r.uid AS uid, NULL AS token
FROM remote_imap r JOIN folder f ON f.id = r.folder
WHERE r.deleting = ? AND r.gone = 1
ORDER BY f.path, r.uidvalidity, r.uid
