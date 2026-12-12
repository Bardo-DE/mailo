INSERT INTO unreadable_imap (folder, uidvalidity, uid, tried_at) VALUES (?, ?, ?, ?)
ON CONFLICT (folder, uidvalidity, uid) DO UPDATE SET tried_at = excluded.tried_at
