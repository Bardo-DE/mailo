DELETE FROM unreadable_imap WHERE folder IN (SELECT id FROM folder WHERE account = ?)
