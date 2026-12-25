DELETE FROM attachment_fts WHERE rowid IN (
  SELECT r.id FROM attachment_text r JOIN message m ON m.id = r.message WHERE m.account = ?
)
