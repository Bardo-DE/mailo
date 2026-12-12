SELECT kind, name, email
FROM message_address
WHERE message = ? AND kind IN ('to', 'cc')
ORDER BY CASE kind WHEN 'to' THEN 0 ELSE 1 END, position
