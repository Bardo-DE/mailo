INSERT INTO contact (address, name, name_rank, name_at, written_count, written_last,
                     received_count, received_last, score, kind, origin, origin_book, account, dismissed_at)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (address) DO UPDATE SET
  name = excluded.name,
  name_rank = excluded.name_rank,
  name_at = excluded.name_at,
  written_count = excluded.written_count,
  written_last = excluded.written_last,
  received_count = excluded.received_count,
  received_last = excluded.received_last,
  score = excluded.score,
  kind = excluded.kind,
  origin = excluded.origin,
  origin_book = excluded.origin_book,
  account = excluded.account,
  dismissed_at = excluded.dismissed_at
