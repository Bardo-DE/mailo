SELECT id, rowid AS rowid, subject, from_name, from_email, body_text
FROM message
WHERE id IN (
