INSERT INTO card_gone (href, book, name, etag, into_card) VALUES (?, ?, ?, ?, ?)
ON CONFLICT (href) DO UPDATE SET
  book = excluded.book,
  name = excluded.name,
  etag = excluded.etag,
  into_card = excluded.into_card
