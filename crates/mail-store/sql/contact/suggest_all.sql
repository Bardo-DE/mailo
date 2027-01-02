SELECT address, name, name_rank, name_at, written_count, written_last, received_count, received_last, score, kind, origin, origin_book, account, dismissed_at
FROM contact
ORDER BY score DESC, address
LIMIT ? OFFSET ?
