INSERT INTO card_group (id, book, href, uid, etag, name, vcard, edit) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  book = excluded.book,
  href = excluded.href,
  uid = excluded.uid,
  etag = excluded.etag,
  name = excluded.name,
  vcard = excluded.vcard,
  edit = excluded.edit
