SELECT m.id
FROM (SELECT id, thread, role, read, starred, reply_marks, raw FROM message
      WHERE account = ?1 ORDER BY date DESC, id DESC LIMIT ?2) AS m
JOIN thread AS t ON t.id = m.thread
WHERE m.role IN ('inbox', 'archive')
  AND m.raw IS NOT NULL
  AND (m.reply_marks <> 0 OR m.starred = 1
       OR (m.role = 'archive' AND m.read = 1 AND t.muted = 0))
  AND NOT EXISTS (SELECT 1 FROM junk_learned AS l WHERE l.message = m.id)
  AND NOT EXISTS (SELECT 1 FROM junk_judged AS j WHERE j.message = m.id)
LIMIT ?3
