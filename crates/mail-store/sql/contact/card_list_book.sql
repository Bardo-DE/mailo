SELECT id, book, href, uid, etag, name, vcard, edit, unsent
FROM card
WHERE book = ?
ORDER BY name COLLATE NOCASE, id
