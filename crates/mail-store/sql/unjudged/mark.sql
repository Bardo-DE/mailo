INSERT INTO unjudged (message, account) VALUES (?, ?)
ON CONFLICT (message) DO NOTHING
