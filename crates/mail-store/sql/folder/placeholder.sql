INSERT INTO folder (account, path, subscribed, holds_mail, listed)
VALUES (?, ?, 0, 1, 0)
ON CONFLICT (account, path) DO NOTHING
