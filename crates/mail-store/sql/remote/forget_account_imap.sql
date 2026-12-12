DELETE FROM remote_imap WHERE folder IN (SELECT id FROM folder WHERE account = ?)
