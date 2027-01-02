SELECT m.id
FROM (SELECT id, from_email, raw FROM message
      WHERE account = ?1 AND role = 'spam' ORDER BY date DESC, id DESC LIMIT ?2) AS m
WHERE m.raw IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM junk_learned AS l WHERE l.message = m.id)
  AND NOT EXISTS (SELECT 1 FROM junk_judged AS j WHERE j.message = m.id)
  AND coalesce((SELECT s.verdict FROM junk_sender AS s WHERE s.address = lower(m.from_email)
                ORDER BY s.id DESC LIMIT 1), 'spam') <> 'ham'
LIMIT ?3
