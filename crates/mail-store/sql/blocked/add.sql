INSERT INTO blocked_sender (pattern, made) VALUES (?, ?) ON CONFLICT (pattern) DO NOTHING
