-- What each account's script stands on, and nothing while nobody is blocked.
SELECT account, part FROM (
  SELECT id AS account, address AS part FROM account
  UNION ALL SELECT id, incoming FROM account
  UNION ALL SELECT account, email FROM identity
)
WHERE EXISTS (SELECT 1 FROM blocked_sender)
ORDER BY account, part
