SELECT card.id, card.book, card.href, card.uid, card.etag, card.name, card.vcard, card.edit,
       card.unsent
FROM card_address
JOIN card ON card.id = card_address.card
WHERE card_address.address = ?
ORDER BY card.id
LIMIT 1
