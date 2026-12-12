SELECT a.message AS message, a.remote_section AS section, a.size AS size
FROM attachment a
WHERE a.remote_section IS NOT NULL
  AND a.message IN (SELECT message FROM in_mailbox WHERE message IS NOT NULL)
ORDER BY a.message, a.position
LIMIT ?3
