SELECT id FROM message
WHERE account = ?1 AND raw IS NULL AND (?2 IS NULL OR date >= ?2)
ORDER BY date DESC, id DESC
LIMIT ?3
