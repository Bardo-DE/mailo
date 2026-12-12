UPDATE message
SET size = max(
  length(CAST(coalesce(body_text, '') AS BLOB))
    + (SELECT coalesce(sum(a.size), 0) FROM attachment a WHERE a.message = message.id),
  coalesce(server_size, 0)
)
WHERE id = ?
