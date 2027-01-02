-- `first` and `last` are when mail came, as far as it can be known. A message's date is its sender's
-- word, so it is taken only for what came in the account's first week, when the mail already there
-- is fetched; after that it is when the message was stored.
SELECT m.from_email, m.from_name, count(*) AS messages,
  min(CASE WHEN m.stored_at < a.created_at + 604800000 THEN m.date ELSE m.stored_at END) AS first,
  max(CASE WHEN m.stored_at < a.created_at + 604800000 THEN m.date ELSE m.stored_at END) AS last
FROM message AS m INDEXED BY message_heard
CROSS JOIN account AS a ON a.id = m.account
WHERE m.from_email IS NOT NULL AND m.role NOT IN ('spam', 'trash')
GROUP BY m.from_email, m.from_name
