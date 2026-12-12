-- The thread id the server gave the message at an address; the address is kept before its message is.
INSERT INTO remote_imap (folder, uidvalidity, uid, thrid) VALUES (?, ?, ?, ?)
ON CONFLICT (folder, uidvalidity, uid) DO UPDATE SET thrid = excluded.thrid
