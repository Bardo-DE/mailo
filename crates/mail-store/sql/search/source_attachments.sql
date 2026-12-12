SELECT name
FROM attachment
WHERE message = ? AND name IS NOT NULL
ORDER BY position
