-- Every address held in one mailbox (?1 account, ?2 path), whatever its protocol, tombstones included.
WITH in_mailbox AS (
  SELECT 'imap' AS protocol, f.path AS path, r.uidvalidity AS uidvalidity, r.uid AS uid,
         NULL AS token, r.message AS message, r.gone AS gone
  FROM remote_imap r JOIN folder f ON f.id = r.folder
  WHERE f.account = ?1 AND f.path = ?2
  UNION ALL
  SELECT 'pop', 'INBOX', NULL, NULL, r.uidl, r.message, r.gone
  FROM remote_pop3 r
  WHERE r.account = ?1 AND ?2 = 'INBOX'
  UNION ALL
  SELECT 'graph', f.path, NULL, NULL, r.graph_id, r.message, r.gone
  FROM remote_graph r JOIN folder f ON f.id = r.folder
  WHERE f.account = ?1 AND f.path = ?2
  UNION ALL
  SELECT 'jmap', '*', NULL, NULL, r.email_id, r.message, r.gone
  FROM remote_jmap r
  WHERE r.account = ?1 AND ?2 = '*'
)
