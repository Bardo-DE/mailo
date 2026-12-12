SELECT id FROM identity
WHERE account = ? AND id != ?
ORDER BY is_default DESC, id
LIMIT 1
