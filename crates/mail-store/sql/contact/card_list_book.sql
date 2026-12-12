SELECT id, book, href, uid, etag, name, vcard, edit
FROM card
WHERE book = ?
ORDER BY name COLLATE NOCASE, id
