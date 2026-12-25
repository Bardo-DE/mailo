DELETE FROM attachment_fts WHERE rowid IN (SELECT id FROM attachment_text WHERE message = ?)
