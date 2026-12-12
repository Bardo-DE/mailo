SELECT id, book, href, uid, etag, name, vcard, edit
FROM card
ORDER BY name COLLATE NOCASE, id
