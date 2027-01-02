SELECT href, book, name, etag, into_card
FROM card_gone
WHERE book = ?
ORDER BY href
