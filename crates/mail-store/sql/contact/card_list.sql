SELECT id, book, href, uid, etag, name, vcard, edit, unsent
FROM card
ORDER BY name COLLATE NOCASE, id
