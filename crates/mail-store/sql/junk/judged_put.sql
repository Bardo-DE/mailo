INSERT INTO junk_judged (message) VALUES (?)
ON CONFLICT (message) DO NOTHING
