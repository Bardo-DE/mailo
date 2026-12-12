INSERT INTO junk_learned (message, verdict) VALUES (?, ?)
ON CONFLICT (message) DO UPDATE SET verdict = excluded.verdict
