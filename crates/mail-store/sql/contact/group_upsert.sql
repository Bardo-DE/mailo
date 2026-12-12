INSERT INTO card_group (id, book, href, uid, name, edit) VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  book = excluded.book,
  href = excluded.href,
  uid = excluded.uid,
  name = excluded.name,
  edit = excluded.edit
