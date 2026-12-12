DELETE FROM message_fts WHERE rowid = (SELECT rowid FROM message WHERE id = ?)
