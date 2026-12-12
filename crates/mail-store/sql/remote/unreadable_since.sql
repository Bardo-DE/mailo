-- ?1 account, ?2 path, ?3 the earliest try.
SELECT 'imap' AS protocol, f.path AS path, r.uidvalidity AS uidvalidity, r.uid AS uid, NULL AS token
FROM unreadable_imap r JOIN folder f ON f.id = r.folder
WHERE f.account = ?1 AND f.path = ?2 AND r.tried_at >= ?3
UNION ALL
SELECT 'pop', 'INBOX', NULL, NULL, r.uidl
FROM unreadable_pop3 r
WHERE r.account = ?1 AND ?2 = 'INBOX' AND r.tried_at >= ?3
UNION ALL
SELECT 'graph', f.path, NULL, NULL, r.graph_id
FROM unreadable_graph r JOIN folder f ON f.id = r.folder
WHERE f.account = ?1 AND f.path = ?2 AND r.tried_at >= ?3
UNION ALL
SELECT 'jmap', '*', NULL, NULL, r.email_id
FROM unreadable_jmap r
WHERE r.account = ?1 AND ?2 = '*' AND r.tried_at >= ?3
