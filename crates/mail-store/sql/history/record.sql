INSERT INTO opened (thread, opened_at)
SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM thread WHERE id = ?1)
ON CONFLICT (thread) DO UPDATE SET opened_at = excluded.opened_at
WHERE excluded.opened_at > opened.opened_at
