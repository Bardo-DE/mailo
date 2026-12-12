SELECT card, address FROM card_address WHERE card IN (SELECT id FROM card WHERE book = ?) ORDER BY card, position
