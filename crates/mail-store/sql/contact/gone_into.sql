SELECT href, book, name, etag, into_card
FROM card_gone
WHERE into_card = ?
ORDER BY href
