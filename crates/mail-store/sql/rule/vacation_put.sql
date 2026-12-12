INSERT INTO vacation (account, vacation, updated_at) VALUES (?, ?, ?)
ON CONFLICT (account) DO UPDATE SET vacation = excluded.vacation, updated_at = excluded.updated_at
