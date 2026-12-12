-- Maps an address to a message; an address that was a tombstone is one no longer.
INSERT INTO remote_imap (folder, uidvalidity, uid, message) VALUES (?, ?, ?, ?)
ON CONFLICT (folder, uidvalidity, uid) DO UPDATE SET message = excluded.message, gone = 0, deleting = NULL
