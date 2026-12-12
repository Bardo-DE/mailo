DELETE FROM unplaced WHERE message IN (SELECT id FROM message WHERE account = ?)
