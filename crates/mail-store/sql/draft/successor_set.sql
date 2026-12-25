INSERT INTO draft_successor (old, new) VALUES (?, ?)
ON CONFLICT (old) DO UPDATE SET new = excluded.new
