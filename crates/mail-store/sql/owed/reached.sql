INSERT INTO server_owed (account, what, change, taken) VALUES (?, ?, 1, 1)
ON CONFLICT (account, what) DO NOTHING
