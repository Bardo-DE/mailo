INSERT INTO unjudged (message, account, since) VALUES (?, ?, ?)
ON CONFLICT (message) DO NOTHING
