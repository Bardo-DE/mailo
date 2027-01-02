SELECT c.address, c.name, c.name_rank, c.name_at, c.written_count, c.written_last,
       c.received_count, c.received_last, c.score, c.kind, c.origin, c.origin_book, c.account, c.dismissed_at
FROM (
  SELECT address FROM contact_key WHERE key >= ? AND key < ?
  UNION
  SELECT address FROM contact_key WHERE key >= ? AND key < ?
) AS k
CROSS JOIN contact AS c ON c.address = k.address
ORDER BY c.score DESC, c.address
LIMIT ? OFFSET ?
