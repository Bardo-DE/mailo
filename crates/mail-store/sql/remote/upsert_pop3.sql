-- Maps an address to a message; an address that was a tombstone is one no longer.
INSERT INTO remote_pop3 (account, uidl, message) VALUES (?, ?, ?)
ON CONFLICT (account, uidl) DO UPDATE SET message = excluded.message, gone = 0, deleting = NULL
