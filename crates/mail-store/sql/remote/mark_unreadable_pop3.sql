INSERT INTO unreadable_pop3 (account, uidl, tried_at) VALUES (?, ?, ?)
ON CONFLICT (account, uidl) DO UPDATE SET tried_at = excluded.tried_at
