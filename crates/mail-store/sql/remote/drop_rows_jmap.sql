-- Every row of one folder (IMAP, Graph) or of the account (POP3, JMAP), tombstones too.
DELETE FROM remote_jmap WHERE account = ?
