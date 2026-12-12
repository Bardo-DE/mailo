DELETE FROM message_fts WHERE rowid IN (SELECT rowid FROM message WHERE account = ?)
