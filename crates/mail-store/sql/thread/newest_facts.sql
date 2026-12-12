SELECT subject, from_name, from_email
FROM message
WHERE thread = ?
ORDER BY date DESC, id DESC
LIMIT 1
