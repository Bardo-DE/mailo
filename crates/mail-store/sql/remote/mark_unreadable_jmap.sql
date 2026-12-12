INSERT INTO unreadable_jmap (account, email_id, tried_at) VALUES (?, ?, ?)
ON CONFLICT (account, email_id) DO UPDATE SET tried_at = excluded.tried_at
