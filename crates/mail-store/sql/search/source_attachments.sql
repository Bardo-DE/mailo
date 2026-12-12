SELECT message, name
FROM attachment
WHERE name IS NOT NULL AND message IN (
