SELECT m.thread
FROM remote_imap r
JOIN folder f ON f.id = r.folder
JOIN message m ON m.id = r.message
WHERE r.thrid = ? AND f.account = ?
LIMIT 1
