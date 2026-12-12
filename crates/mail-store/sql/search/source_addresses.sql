SELECT message, kind, name, email
FROM message_address
WHERE kind IN ('to', 'cc') AND message IN (
