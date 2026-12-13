SELECT a.message AS message, a.remote_section AS section, a.size AS size
FROM attachment a
JOIN message m ON m.id = a.message
WHERE a.remote_section IS NOT NULL
  AND a.message IN (SELECT message FROM in_mailbox WHERE message IS NOT NULL)
-- Smallest first, so a pass's share brings the most parts; then the newest mail.
ORDER BY a.size ASC, m.date DESC, a.message DESC, a.position ASC
LIMIT ?3
