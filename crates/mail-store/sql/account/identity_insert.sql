INSERT INTO identity (id, account, name, email, reply_name, reply_email, is_default)
VALUES (?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO NOTHING
