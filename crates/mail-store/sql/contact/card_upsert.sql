INSERT INTO card (id, book, href, uid, etag, name, vcard, edit, unsent)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  book = excluded.book,
  href = excluded.href,
  uid = excluded.uid,
  etag = excluded.etag,
  name = excluded.name,
  vcard = excluded.vcard,
  edit = excluded.edit,
  unsent = excluded.unsent
