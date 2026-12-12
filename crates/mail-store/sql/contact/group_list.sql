SELECT id, book, href, uid, etag, name, vcard, edit
FROM card_group
ORDER BY name COLLATE NOCASE, id
