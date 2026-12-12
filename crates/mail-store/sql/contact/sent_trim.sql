DELETE FROM contact_sent WHERE id NOT IN (SELECT id FROM contact_sent ORDER BY id DESC LIMIT ?)
