-- The parts whose bytes are held here and whose words have not been read, newest message first.
SELECT a.message, a.position, a.name, a.mime, a.size, a.blob, a.part_in_raw, m.raw
FROM attachment a
JOIN message m ON m.id = a.message
LEFT JOIN attachment_text r ON r.message = a.message AND r.position = a.position
WHERE (a.blob IS NOT NULL OR (a.part_in_raw IS NOT NULL AND m.raw IS NOT NULL))
  AND (r.id IS NULL OR (r.done = 0 AND r.tries < 2))
ORDER BY m.date DESC, a.message, a.position
LIMIT ?
