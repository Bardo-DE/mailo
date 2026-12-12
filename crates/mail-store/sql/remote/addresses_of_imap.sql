SELECT r.message AS message, 'imap' AS protocol, f.path AS path, r.uidvalidity AS uidvalidity, r.uid AS uid, NULL AS token
FROM remote_imap r JOIN folder f ON f.id = r.folder
WHERE r.message = ?
ORDER BY f.path, r.uidvalidity, r.uid
