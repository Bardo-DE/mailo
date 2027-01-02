SELECT address_book.url
FROM address_book
JOIN contact_source ON contact_source.id = address_book.source
WHERE address_book.read_only = 0 AND contact_source.enabled = 1
ORDER BY contact_source.rowid, address_book.url
LIMIT 1
